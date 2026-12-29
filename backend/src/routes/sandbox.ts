import { Router } from "express";
import crypto from "node:crypto";

const router = Router();

interface SandboxEscrow {
  id: string;
  title: string;
  rail: "stripe-test" | "base-sepolia-usdc";
  totalUsd: number;
  lockedUsd: number;
  releasedUsd: number;
  refundedUsd: number;
  status: "FUNDED" | "SUBMITTED" | "PARTIAL_DISPUTE" | "RELEASED";
  txHash: string;
  receiptId: string;
  updatedAt: string;
}

const sessions = new Map<string, SandboxEscrow>();

// POST /api/sandbox/fund — create & fund a sandbox escrow checkout
router.post("/fund", (req, res) => {
  const { title = "Beta Milestone Escrow", amountUsd = 250, rail = "base-sepolia-usdc" } = req.body || {};
  const totalUsd = Number(amountUsd);
  if (!Number.isFinite(totalUsd) || totalUsd <= 0 || totalUsd > 10000) {
    return res.status(400).json({ error: "amountUsd must be between 1 and 10000." });
  }
  const id = `sbx_${crypto.randomBytes(4).toString("hex")}`;
  const txHash = `0x${crypto.randomBytes(32).toString("hex")}`;
  const escrow: SandboxEscrow = {
    id,
    title: String(title).slice(0, 80),
    rail: rail === "stripe-test" ? "stripe-test" : "base-sepolia-usdc",
    totalUsd,
    lockedUsd: totalUsd,
    releasedUsd: 0,
    refundedUsd: 0,
    status: "FUNDED",
    txHash,
    receiptId: `rcpt_${crypto.randomBytes(6).toString("hex")}`,
    updatedAt: new Date().toISOString(),
  };
  sessions.set(id, escrow);
  return res.status(201).json(escrow);
});

// POST /api/sandbox/:id/action — submit, auto_release (48h), or partial_dispute
router.post("/:id/action", (req, res) => {
  const escrow = sessions.get(req.params.id);
  if (!escrow) {
    return res.status(404).json({ error: "Sandbox escrow session not found. Fund a new one first." });
  }
  const { action, disputedPercent = 20 } = req.body || {};

  if (action === "submit") {
    escrow.status = "SUBMITTED";
  } else if (action === "auto_release") {
    escrow.releasedUsd = escrow.totalUsd;
    escrow.lockedUsd = 0;
    escrow.status = "RELEASED";
  } else if (action === "partial_dispute") {
    const pct = Math.min(99, Math.max(1, Number(disputedPercent) || 20));
    const held = Math.round((escrow.totalUsd * pct) / 100);
    const immediateRelease = escrow.totalUsd - held;
    escrow.releasedUsd = immediateRelease;
    escrow.lockedUsd = held;
    escrow.status = "PARTIAL_DISPUTE";
  } else {
    return res.status(400).json({ error: "Invalid action. Use submit, auto_release, or partial_dispute." });
  }

  escrow.txHash = `0x${crypto.randomBytes(32).toString("hex")}`;
  escrow.updatedAt = new Date().toISOString();
  return res.json(escrow);
});

export default router;
