import React from "react";
import type { TierMeta } from "../utils/hexScore";

/** Full max order from a two-letter primary order: "QW" → ["Q", "W", "E"]. */
export function fullSkillOrder(order: string): string[] {
  const head = order.toUpperCase().split("").filter((k) => "QWE".includes(k));
  return [...head, ...["Q", "W", "E"].filter((k) => !head.includes(k))].slice(0, 3);
}

/** Raised 3D keycaps showing the max order, R as a small badge on the first key. */
export const SkillKeycaps: React.FC<{ order: string; size?: "md" | "lg" }> = ({ order, size = "lg" }) => {
  const keys = fullSkillOrder(order);
  return (
    <div className={`keycap-row ${size}`}>
      {keys.map((k, i) => (
        <React.Fragment key={k}>
          {i > 0 && <span className="keycap-sep">›</span>}
          <span className={`keycap3d ${i === 0 ? "lead" : ""}`}>
            {k}
            {i === 0 && <span className="keycap-r">R</span>}
          </span>
        </React.Fragment>
      ))}
    </div>
  );
};

/** Bronze gauge ring; `value` in 0..1. */
export const GaugeRing: React.FC<{ value: number; size?: number; stroke?: number; children?: React.ReactNode }> = ({
  value,
  size = 44,
  stroke = 4,
  children,
}) => {
  const r = (size - stroke) / 2;
  const c = 2 * Math.PI * r;
  const v = Math.max(0, Math.min(1, value));
  return (
    <span className="gauge-ring" style={{ width: size, height: size }}>
      <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`}>
        <circle cx={size / 2} cy={size / 2} r={r} className="gauge-track" strokeWidth={stroke} fill="none" />
        <circle
          cx={size / 2}
          cy={size / 2}
          r={r}
          className="gauge-fill"
          strokeWidth={stroke}
          fill="none"
          strokeLinecap="round"
          strokeDasharray={`${c * v} ${c}`}
          transform={`rotate(-90 ${size / 2} ${size / 2})`}
        />
      </svg>
      {children && <span className="gauge-inner">{children}</span>}
    </span>
  );
};

/** Tier badge styled per tier (夯 hexagon, 顶级 gold, 人上人 slate…). */
export const TierBadge: React.FC<{ tier: TierMeta; className?: string }> = ({ tier, className = "" }) => (
  <span className={`tier-badge t-${tier.tier} ${className}`}>{tier.label}</span>
);

/** Section title with a Chinese label and an engraved English caption. */
export const SecTitle: React.FC<{ cn: string; en?: string; children?: React.ReactNode }> = ({ cn, en, children }) => (
  <span className="gc-title">
    {cn}
    {en && <span className="en">{en}</span>}
    {children}
  </span>
);
