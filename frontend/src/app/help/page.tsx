"use client";
import React, { useEffect, useState } from "react";
import Link from "next/link";

export default function HelpPage() {
  const [health, setHealth] = useState<"checking" | "ok" | "offline">("checking");

  useEffect(() => {
    fetch("/api/health")
      .then((r) => (r.ok ? setHealth("ok") : setHealth("offline")))
      .catch(() => setHealth("offline"));
  }, []);

  return (
    <div className="flex flex-col gap-8 py-2">
      <header className="flex flex-col gap-2">
        <span className="badge badge--active w-fit">● Help &amp; System Status</span>
        <h1 className="text-3xl sm:text-4xl font-bold">Help, Status &amp; Recovery</h1>
      </header>

      <section className="card flex flex-wrap items-center justify-between gap-4">
        <div>
          <h2 className="text-lg font-bold">Backend API Status</h2>
          <p className="text-sm text-[var(--text-secondary)]">
            {health === "ok"
              ? "API is reachable. Live contract sync and sandbox checkout are active."
              : health === "offline"
              ? "Backend API is currently unreachable. Start the backend server or use local preview mode."
              : "Checking API health..."}
          </p>
        </div>
        <span className={`badge ${health === "ok" ? "badge--released" : "badge--pending"}`}>
          {health === "ok" ? "✓ Operational" : health === "offline" ? "◷ Local / Offline" : "● Checking"}
        </span>
      </section>

      <section className="grid grid-cols-1 md:grid-cols-3 gap-6">
        <div className="card flex flex-col gap-2">
          <h3 className="text-base font-bold">Offline Mode</h3>
          <p className="text-sm text-[var(--text-secondary)]">
            If the API is offline, existing on-chain escrow funds remain safe. Retry after starting the backend on port 4000.
          </p>
        </div>
        <div className="card flex flex-col gap-2">
          <h3 className="text-base font-bold">Session Expired</h3>
          <p className="text-sm text-[var(--text-secondary)]">
            Session cookies expire after 1 hour. Open <Link href="/login" className="underline">Sign In</Link> and click <em>Verify Session</em>.
          </p>
        </div>
        <div className="card flex flex-col gap-2">
          <h3 className="text-base font-bold">Contact &amp; Escalation</h3>
          <p className="text-sm text-[var(--text-secondary)]">
            For beta support or dispute questions, open an issue in the FairPay repository or visit <Link href="/arbitrate" className="underline">Dispute Queue</Link>.
          </p>
        </div>
      </section>
    </div>
  );
}
