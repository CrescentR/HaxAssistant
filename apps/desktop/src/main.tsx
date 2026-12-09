import React, { useEffect, useState } from "react";
import ReactDOM from "react-dom/client";
import { Activity, History, LayoutGrid, Moon, Settings, Sun, Users, X } from "lucide-react";
import {
  loadDatabase,
  loadSettings,
  resolveTheme,
  saveSettings,
  type LoadedHexBoxDatabase,
} from "./api/dataService";
import {
  isTauriRuntime,
  subscribeCloseRequested,
  subscribeDatasetUpdated,
  subscribeLcuStatus,
  subscribeOverlayState,
  subscribeSettingsUpdated,
  subscribeUpdateAvailable,
  tauriGetOverlayState,
  tauriGetSettings,
  tauriHandleMainClose,
  tauriProbeLcuStatus,
  tauriToggleOverlay,
  tauriUpdateSettings,
} from "./api/tauriBridge";
import type {
  AppSettings,
  AppUpdateInfo,
  LcuStatus,
  OverlayStatePayload,
  ThemeKey,
} from "./types/hexbox";
import { OngoingWorkspace } from "./views/OngoingWorkspace";
import { HexdataDataView } from "./views/HexdataDataView";
import { RecommendView } from "./views/RecommendView";
import { KaiheiView } from "./views/KaiheiView";
import { PersonalHistoryView } from "./views/PersonalHistoryView";
import { SettingsHubView } from "./views/SettingsHubView";
import { OverlayApp, type OverlayKind } from "./overlays/OverlayApp";
import { buildDemoOverlayState, DEMO_HISTORY_ENABLED } from "./dev/demoHistory";
import "./styles/replica.css";
import "./styles/piltover.css";

type NavKey = "ongoing" | "heroes" | "review" | "kaihei" | "settings";

const NAV_ITEMS: Array<{ key: NavKey; label: string; icon: React.ReactNode }> = [
  { key: "ongoing", label: "对局工作台", icon: <Activity size={15} /> },
  { key: "heroes", label: "英雄图鉴", icon: <LayoutGrid size={15} /> },
  { key: "review", label: "复盘与战绩", icon: <History size={15} /> },
  { key: "kaihei", label: "开黑标记", icon: <Users size={15} /> },
  { key: "settings", label: "设置", icon: <Settings size={15} /> },
];

const THEMES: Array<{ key: ThemeKey; label: string; icon: React.ReactNode }> = [
  { key: "brass", label: "日间 · 铜钟纸面", icon: <Sun size={14} /> },
  { key: "brass-night", label: "夜间 · 暗铜石板", icon: <Moon size={14} /> },
];

const PHASE_LABELS: Record<string, string> = {
  None: "大厅",
  Lobby: "房间中",
  Matchmaking: "匹配中",
  ReadyCheck: "确认对局",
  ChampSelect: "选人中",
  InProgress: "对局中",
  Reconnect: "重连中",
  PreEndOfGame: "结算中",
  EndOfGame: "对局结束",
  WaitingForStats: "等待结算",
};

/** Brass horology badge: an octagonal gear ring around a hextech core. */
const GearLogo: React.FC = () => (
  <div className="gear-logo" aria-hidden="true">
    <svg width="38" height="38" viewBox="0 0 40 40" fill="none">
      <g stroke="currentColor" strokeWidth="2.4" strokeLinejoin="round">
        {Array.from({ length: 8 }, (_, i) => (
          <rect key={i} x="17.6" y="2.2" width="4.8" height="6" rx="1" transform={`rotate(${i * 45} 20 20)`} fill="currentColor" />
        ))}
        <circle cx="20" cy="20" r="12.5" fill="var(--glass-strong)" />
      </g>
      <circle cx="20" cy="20" r="8.2" stroke="currentColor" strokeWidth="1.2" strokeDasharray="1.6 1.6" />
      <path d="M20 13.6L25.2 16.8V23.2L20 26.4L14.8 23.2V16.8L20 13.6Z" fill="currentColor" fillOpacity="0.9" />
      <circle cx="20" cy="20" r="2.2" fill="var(--glass-strong)" />
    </svg>
  </div>
);

const App: React.FC = () => {
  const [db, setDb] = useState<LoadedHexBoxDatabase | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<NavKey>("ongoing");
  /** Inside 英雄图鉴: the deep build page for `selectedHero`. */
  const [heroDetailOpen, setHeroDetailOpen] = useState(false);
  const [selectedHero, setSelectedHero] = useState<string>("");
  const [settings, setSettings] = useState<AppSettings>(() => loadSettings());
  const [overlayPreview, setOverlayPreview] = useState<OverlayKind | null>(null);
  const [lcuStatus, setLcuStatus] = useState<LcuStatus>({
    client_running: false,
    connected: false,
    phase: "Disconnected",
    port: null,
    summoner_name: null,
    lockfile_path: null,
  });
  const [liveOverlayState, setLiveOverlayState] = useState<OverlayStatePayload | null>(null);
  const [closePromptOpen, setClosePromptOpen] = useState(false);
  const [rememberClose, setRememberClose] = useState(false);
  const [pendingUpdate, setPendingUpdate] = useState<AppUpdateInfo | null>(null);

  // Single entry point for every database refresh (startup, background update,
  // manual sync) so the selected hero and the error banner follow the data shown.
  const applyDatabase = (fresh: LoadedHexBoxDatabase) => {
    setDb(fresh);
    setLoadError(null);
    setSelectedHero((current) =>
      fresh.champions.some((c) => c.hero === current) ? current : fresh.champions[0].hero
    );
  };

  useEffect(() => {
    let active = true;
    const refresh = (force: boolean) => {
      loadDatabase(force)
        .then((fresh) => {
          if (active) applyDatabase(fresh);
        })
        .catch((err) => {
          if (active) setLoadError(err instanceof Error ? err.message : String(err));
        });
    };
    refresh(false);
    const unlisten = subscribeDatasetUpdated(() => refresh(true));
    return () => {
      active = false;
      unlisten.then((fn) => fn()).catch(() => {});
    };
  }, []);

  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    tauriGetSettings()
      .then((remote) => {
        if (active && remote) {
          saveSettings(remote);
          setSettings(remote);
        }
      })
      .catch(() => {});
    tauriProbeLcuStatus()
      .then((status) => {
        if (active && status) setLcuStatus(status);
      })
      .catch(() => {});
    tauriGetOverlayState()
      .then((state) => {
        if (active && state) setLiveOverlayState(state);
      })
      .catch(() => {});

    const unlisteners: Array<Promise<() => void>> = [
      subscribeLcuStatus((status) => {
        if (active) setLcuStatus(status);
      }),
      subscribeOverlayState((state) => {
        if (active) setLiveOverlayState(state);
      }),
      subscribeSettingsUpdated((remote) => {
        if (active) {
          saveSettings(remote);
          setSettings(remote);
        }
      }),
      subscribeCloseRequested(() => {
        if (active) setClosePromptOpen(true);
      }),
      subscribeUpdateAvailable((info) => {
        if (active) setPendingUpdate(info);
      }),
    ];

    return () => {
      active = false;
      unlisteners.forEach((p) => p.then((fn) => fn()).catch(() => {}));
    };
  }, []);

  const theme = resolveTheme(settings.appearance_mode);
  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  const handleUpdateSettings = (patch: Partial<AppSettings>) => {
    const next = saveSettings(patch);
    setSettings(next);
    tauriUpdateSettings(next).catch(() => {});
  };

  const handleCloseChoice = (action: "tray" | "exit") => {
    setClosePromptOpen(false);
    tauriHandleMainClose(action, rememberClose).catch(() => {});
  };

  const openHeroDetail = (heroName: string) => {
    setSelectedHero(heroName);
    setHeroDetailOpen(true);
    setActiveTab("heroes");
  };

  const handleOpenOverlayPreview = (kind: string) => {
    const valid: OverlayKind[] = ["augment", "item", "champ-select", "player-scores", "death-hint"];
    const resolved: OverlayKind = valid.includes(kind as OverlayKind) ? (kind as OverlayKind) : "augment";
    if (isTauriRuntime()) {
      tauriToggleOverlay(resolved).catch(() => setOverlayPreview(resolved));
      return;
    }
    setOverlayPreview(resolved);
  };

  const desktop = isTauriRuntime();
  const ocrReady = liveOverlayState?.liveGameReady === true;
  const liveLabel = !desktop
    ? "Web 预览"
    : lcuStatus.connected
      ? `LCU · ${PHASE_LABELS[lcuStatus.phase] ?? lcuStatus.phase}${ocrReady ? " · OCR 就绪" : ""}`
      : lcuStatus.client_running
        ? "客户端已启动 · LCU 未连接"
        : "LCU 未连接";
  const summonerName = lcuStatus.summoner_name?.trim() || "";

  return (
    <div className="app-root">
      <div className="aurora-layer" />

      <header className="topbar">
        <div className="brand-lockup">
          <GearLogo />
          <div className="brand-text-col">
            <span className="brand-title">HaxAssistant</span>
            <span className="brand-sub">海克斯大乱斗助手</span>
          </div>
          <span className="patch-chip">Patch {db?.patch ?? "—"} · ARAM Mayhem</span>
        </div>

        <nav className="island-dock" aria-label="主导航">
          {NAV_ITEMS.map((item) => (
            <button
              key={item.key}
              type="button"
              className={`dock-btn ${activeTab === item.key ? "active" : ""}`}
              aria-current={activeTab === item.key ? "page" : undefined}
              title={item.label}
              onClick={() => {
                if (item.key === "heroes" && activeTab === "heroes") setHeroDetailOpen(false);
                setActiveTab(item.key);
              }}
            >
              {item.icon}
              <span className="lbl">{item.label}</span>
            </button>
          ))}
        </nav>

        <div className="topbar-right">
          <div className="theme-switch" role="radiogroup" aria-label="主题">
            {THEMES.map((t) => (
              <button
                key={t.key}
                type="button"
                role="radio"
                aria-checked={theme === t.key}
                className={`theme-btn ${theme === t.key ? "active" : ""}`}
                title={t.label}
                aria-label={t.label}
                onClick={() => handleUpdateSettings({ appearance_mode: t.key })}
              >
                {t.icon}
              </button>
            ))}
          </div>
          <div className="live-chip" title={liveLabel}>
            <span className={`pulse-dot ${lcuStatus.connected ? "on" : lcuStatus.client_running ? "warn" : ""}`} />
            <span>{liveLabel}</span>
          </div>
          <button
            type="button"
            className="summoner-mini-chip"
            title="查看复盘与战绩"
            onClick={() => setActiveTab("review")}
          >
            <span className="summoner-avatar">{summonerName ? summonerName.slice(0, 1) : "?"}</span>
            <span className="summoner-mini-name">{summonerName || "未登录"}</span>
            <span className="summoner-mini-meta">战绩 →</span>
          </button>
        </div>
      </header>

      <main className="view-stage">
        {pendingUpdate?.available && (
          <div className="banner-row accent">
            <span>
              发现新版本 {pendingUpdate.version}（当前 {pendingUpdate.currentVersion}）
            </span>
            <div className="row">
              <button
                className="btn primary sm"
                onClick={() => {
                  setPendingUpdate(null);
                  setActiveTab("settings");
                }}
              >
                查看并更新
              </button>
              <button className="btn ghost sm" onClick={() => setPendingUpdate(null)}>
                稍后
              </button>
            </div>
          </div>
        )}

        {loadError && (
          <div className="banner-row error" role="alert">
            {db ? "数据刷新失败，继续使用已加载的数据：" : "数据加载失败："}
            {loadError}
          </div>
        )}

        {!db && !loadError && <div className="glass-card loading-card">正在加载海克斯数据库…</div>}

        {db && activeTab === "ongoing" && (
          <OngoingWorkspace
            db={db}
            settings={settings}
            lcuStatus={lcuStatus}
            liveOverlayState={liveOverlayState}
            onOpenHeroRecommend={openHeroDetail}
            onOpenOverlayPreview={handleOpenOverlayPreview}
          />
        )}
        {db && activeTab === "heroes" && !heroDetailOpen && (
          <HexdataDataView db={db} onSelectHero={openHeroDetail} />
        )}
        {db && activeTab === "heroes" && heroDetailOpen && (
          <RecommendView
            db={db}
            heroName={selectedHero}
            onSelectHero={setSelectedHero}
            onBack={() => setHeroDetailOpen(false)}
          />
        )}
        {db && activeTab === "kaihei" && <KaiheiView />}
        {db && activeTab === "review" && (
          <PersonalHistoryView
            db={db}
            onSelectHero={openHeroDetail}
            valueMode={settings.augment_value_mode}
            liveOverlayState={liveOverlayState}
          />
        )}
        {db && activeTab === "settings" && (
          <SettingsHubView
            db={db}
            settings={settings}
            onUpdateSettings={handleUpdateSettings}
            onOpenOverlayPreview={handleOpenOverlayPreview}
          />
        )}
      </main>

      {closePromptOpen && (
        <div className="overlay-modal-backdrop" onClick={() => setClosePromptOpen(false)}>
          <div className="glass-card close-prompt" onClick={(e) => e.stopPropagation()}>
            <h3>关闭 HaxAssistant</h3>
            <div className="card-sub">
              最小化到托盘后，悬浮窗、自动接受对局和 OCR 会继续工作；点托盘图标可以重新打开主窗口。
            </div>
            <label className="setting-row">
              <span>记住我的选择（可在设置中修改）</span>
              <input type="checkbox" checked={rememberClose} onChange={(e) => setRememberClose(e.target.checked)} />
            </label>
            <div className="row" style={{ justifyContent: "flex-end" }}>
              <button className="btn ghost sm" onClick={() => setClosePromptOpen(false)}>
                取消
              </button>
              <button className="btn ghost sm" onClick={() => handleCloseChoice("exit")}>
                退出程序
              </button>
              <button className="btn primary sm" onClick={() => handleCloseChoice("tray")}>
                最小化到托盘
              </button>
            </div>
          </div>
        </div>
      )}

      {overlayPreview && db && (
        <div className="overlay-modal-backdrop" onClick={() => setOverlayPreview(null)}>
          <div className="overlay-modal-shell" onClick={(e) => e.stopPropagation()}>
            <div className="overlay-modal-bar">
              <span>悬浮窗预览 · {overlayPreview}</span>
              <div className="overlay-modal-actions">
                <a
                  href={`/overlay.html?overlay=${overlayPreview}`}
                  target="_blank"
                  rel="noreferrer"
                  className="btn ghost sm"
                >
                  独立窗口打开
                </a>
                <button className="btn ghost sm" onClick={() => setOverlayPreview(null)}>
                  <X size={14} /> 关闭
                </button>
              </div>
            </div>
            <div className="overlay-modal-content">
              <div style={{ width: overlayPreview === "augment" ? 980 : 460, maxWidth: "100%" }}>
                <OverlayApp
                  kind={overlayPreview}
                  db={db}
                  liveState={
                    liveOverlayState ?? (DEMO_HISTORY_ENABLED && !desktop ? buildDemoOverlayState(db) : undefined)
                  }
                  valueMode={settings.augment_value_mode}
                />
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
