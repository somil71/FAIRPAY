import React from "react";

type StatusKind = "released" | "held" | "disputed" | "locked";

const STATUS_MAP: Record<StatusKind, { icon: string; className: string; defaultLabel: string }> = {
  released: { icon: "✓", className: "badge--released", defaultLabel: "Released" },
  held:     { icon: "◷", className: "badge--pending",  defaultLabel: "Under Review" },
  disputed: { icon: "⚠", className: "badge--disputed", defaultLabel: "Disputed" },
  locked:   { icon: "●", className: "badge--active",   defaultLabel: "Locked" },
};

function mapStatusString(status?: string): StatusKind {
  const s = (status || "").toUpperCase();
  if (s === "RELEASED" || s === "COMPLETED") return "released";
  if (s === "DISPUTED" || s === "IN_DISPUTE") return "disputed";
  if (s === "SUBMITTED" || s === "PARTIAL_DISPUTE" || s === "PARTIAL") return "held";
  return "locked";
}

export function StatusBadge({
  kind,
  status,
  label,
}: {
  kind?: StatusKind;
  status?: string;
  label?: string;
}) {
  const resolvedKind = kind || mapStatusString(status);
  const cfg = STATUS_MAP[resolvedKind];
  return (
    <span className={`badge ${cfg.className}`}>
      <span aria-hidden="true">{cfg.icon}</span>
      <span>{label || status || cfg.defaultLabel}</span>
    </span>
  );
}

export default StatusBadge;
