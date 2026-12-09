import React, { useEffect, useRef, useState } from "react";
import ReactDOM from "react-dom/client";
import { loadDatabase, loadSettings, type LoadedHexBoxDatabase } from "./api/dataService";
import {
  isTauriRuntime,
  subscribeDatasetUpdated,
  subscribeOverlayState,
  subscribeSettingsUpdated,
  subscribeShopHint,
  tauriGetItemPlan,
  tauriGetOverlayState,
  tauriGetSettings,
  tauriResetOverlayPosition,
  tauriResetOverlayZoom,
  tauriStartOverlayDrag,
  tauriToggleShopHint,
  tauriZoomOverlay,
} from "./api/tauriBridge";
import { ShoppingBag } from "lucide-react";
import type { AppSettings, ItemPlan, OverlayStatePayload } from "./types/hexbox";
import { OverlayApp, type OverlayKind } from "./overlays/OverlayApp";
import "./styles/replica.css";
import "./styles/piltover.css";

function resolveOverlayKind(): OverlayKind {
  const params = new URLSearchParams(window.location.search);
  const raw = params.get("overlay") || "augment";
  const allowed: OverlayKind[] = [
    "augment",
    "item",
    "champ-select",
    "player-scores",
    "death-hint",
    "item-launcher",
  ];
  return allowed.includes(raw as OverlayKind) ? (raw as OverlayKind) : "augment";
}

/** Pointer travel (px) that turns a press on the launcher into a drag. */
const DRAG_THRESHOLD = 4;

const ORB_R = 21;
const ORB_C = 2 * Math.PI * ORB_R;

/**
 * The in-game shopping orb. Its window is exactly the orb, so it never covers
 * the game beyond it; a click toggles the panel, a drag moves it. The outer ring
 * fills as the current gold approaches the next planned item.
 */
const ItemLauncher: React.FC<{ settings: AppSettings; liveState: OverlayStatePayload | null }> = ({
  settings,
  liveState,
}) => {
  const [panelOpen, setPanelOpen] = useState(false);
  const [plan, setPlan] = useState<ItemPlan | null>(null);
  const press = useRef<{ x: number; y: number; dragged: boolean } | null>(null);

  useEffect(() => {
    let active = true;
    const unlisten = subscribeShopHint((v) => {
      if (active) setPanelOpen(v.panel);
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn()).catch(() => {});
    };
  }, []);

  const goldKey = Math.floor((liveState?.currentGold ?? 0) / 25);
  const ownedKey = (liveState?.ownedItemIds ?? []).join(",");
  const hero = liveState?.heroName ?? "";
  useEffect(() => {
    if (!liveState?.liveGameReady) {
      setPlan(null);
      return;
    }
    let active = true;
    tauriGetItemPlan({})
      .then((p) => {
        if (active) setPlan(p);
      })
      .catch(() => {});
    return () => {
      active = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [liveState?.liveGameReady, hero, goldKey, ownedKey]);

  const next = plan && plan.heroName === hero ? plan.nextItem : null;
  const gold = liveState?.currentGold ?? 0;
  const progress = next ? Math.max(0, Math.min(1, gold / Math.max(1, gold + (plan?.goldShort ?? 0)))) : 0;
  const label = panelOpen ? "收起出装推荐" : next ? `打开出装推荐 · 下一件 ${next.itemName}` : "打开出装推荐";

  return (
    <button
      type="button"
      className={`prism-orb ${panelOpen ? "open" : ""}`}
      title={label}
      aria-label={label}
      aria-pressed={panelOpen}
      style={{
        opacity: Math.max(0.5, Math.min(1, (settings.overlay_opacity || 95) / 100)),
        zoom: `${settings.overlay_zoom || 100}%`,
      }}
      onPointerDown={(e) => {
        if (e.button === 0) press.current = { x: e.screenX, y: e.screenY, dragged: false };
      }}
      onPointerMove={(e) => {
        const p = press.current;
        if (!p || p.dragged || (e.buttons & 1) === 0) return;
        if (Math.hypot(e.screenX - p.x, e.screenY - p.y) >= DRAG_THRESHOLD) {
          p.dragged = true;
          tauriStartOverlayDrag().catch(() => {});
        }
      }}
      onClick={() => {
        const dragged = press.current?.dragged;
        press.current = null;
        if (dragged) return;
        tauriToggleShopHint()
          .then((v) => {
            if (v) setPanelOpen(v.panel);
          })
          .catch(() => {});
      }}
    >
      <svg className="ring-svg" width="48" height="48" viewBox="0 0 48 48" aria-hidden="true">
        <defs>
          <linearGradient id="orbGrad" x1="0" y1="0" x2="1" y2="1">
            <stop offset="0%" stopColor="#c8aa6e" />
            <stop offset="55%" stopColor="#a07c45" />
            <stop offset="100%" stopColor="#8c6a3a" />
          </linearGradient>
        </defs>
        <circle cx="24" cy="24" r={ORB_R} stroke="rgba(255,255,255,0.12)" strokeWidth="3" fill="none" />
        <circle
          cx="24"
          cy="24"
          r={ORB_R}
          stroke="url(#orbGrad)"
          strokeWidth="3"
          fill="none"
          strokeLinecap="round"
          strokeDasharray={`${ORB_C * progress} ${ORB_C}`}
        />
      </svg>
      <span className="prism-orb-core">
        <ShoppingBag size={16} aria-hidden="true" />
      </span>
    </button>
  );
};

const OverlayEntry: React.FC = () => {
  const [db, setDb] = useState<LoadedHexBoxDatabase | null>(null);
  const [liveState, setLiveState] = useState<OverlayStatePayload | null>(null);
  const [settings, setSettings] = useState<AppSettings>(() => loadSettings());
  const kind = resolveOverlayKind();

  useEffect(() => {
    // The launcher is only a button; it needs no dataset.
    if (kind === "item-launcher") return;
    let active = true;
    const refresh = (force: boolean) => {
      // A failed reload keeps whatever the overlay is already showing.
      loadDatabase(force)
        .then((fresh) => {
          if (active) setDb(fresh);
        })
        .catch(() => {});
    };
    refresh(false);
    const unlisten = subscribeDatasetUpdated(() => refresh(true));
    return () => {
      active = false;
      unlisten.then((fn) => fn()).catch(() => {});
    };
  }, [kind]);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    tauriGetOverlayState()
      .then((st) => {
        if (active && st) setLiveState(st);
      })
      .catch(() => {});
    tauriGetSettings()
      .then((s) => {
        if (active && s) setSettings(s);
      })
      .catch(() => {});

    const unlisteners = [
      subscribeOverlayState((st) => {
        if (active) setLiveState(st);
      }),
      subscribeSettingsUpdated((s) => {
        if (active) setSettings(s);
      }),
    ];

    return () => {
      active = false;
      unlisteners.forEach((p) => p.then((fn) => fn()).catch(() => {}));
    };
  }, []);

  // Dragging the header moves the frameless window; the host remembers where it ends up.
  const handleMouseDown = (e: React.MouseEvent) => {
    if (e.button !== 0) return;
    const target = e.target as HTMLElement;
    if (target.closest("button, input, select, a") || !target.closest(".hud-drag")) return;
    tauriStartOverlayDrag().catch(() => {});
  };

  if (kind === "item-launcher") {
    return <ItemLauncher settings={settings} liveState={liveState} />;
  }

  if (!db) {
    return (
      <div className="hud">
        <div className="hud-empty">正在初始化悬浮窗数据…</div>
      </div>
    );
  }

  return (
    <div
      className="overlay-shell"
      onMouseDown={handleMouseDown}
      style={{
        opacity: Math.max(0.5, Math.min(1, (settings.overlay_opacity || 95) / 100)),
        zoom: `${settings.overlay_zoom || 100}%`,
      }}
    >
      <div className="overlay-tools">
        <button title="缩小" onClick={() => tauriZoomOverlay(-1).catch(() => {})}>
          −
        </button>
        <button title="恢复默认大小" onClick={() => tauriResetOverlayZoom().catch(() => {})}>
          {settings.overlay_zoom || 100}%
        </button>
        <button title="放大" onClick={() => tauriZoomOverlay(1).catch(() => {})}>
          +
        </button>
        <button title="重置位置" onClick={() => tauriResetOverlayPosition(kind).catch(() => {})}>
          ⌖
        </button>
      </div>
      <OverlayApp kind={kind} db={db} liveState={liveState ?? undefined} valueMode={settings.augment_value_mode} />
    </div>
  );
};

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <OverlayEntry />
  </React.StrictMode>
);
