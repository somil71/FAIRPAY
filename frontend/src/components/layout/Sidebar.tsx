"use client";
import React, { useState, useEffect } from "react";
import Link from "next/link";
import { usePathname } from "next/navigation";
import WalletButton from "./WalletButton";
import { useAccount } from "wagmi";
import { useAppStore } from "@/store/appStore";

interface NavItem {
  label: string;
  href: string;
  section?: string;
  accent?: boolean;
}

const NAVIGATION: NavItem[] = [
  { label: "Home", href: "/", section: "Platform" },
  { label: "Live Sandbox", href: "/sandbox", accent: true },
  { label: "How It Works", href: "/how-it-works" },
  { label: "Job Board", href: "/jobs" },
  { label: "Arbitration", href: "/arbitrate" },
  { label: "Dashboard", href: "/dashboard", section: "Workspace" },
  { label: "My Contracts", href: "/contracts" },
  { label: "New Contract", href: "/create" },
  { label: "Settings", href: "/settings" },
];

export default function Sidebar() {
  const pathname = usePathname();
  const { address, isConnected } = useAccount();
  const backendOnline = useAppStore((s) => s.backendConnected);
  const [mounted, setMounted] = useState(false);

  useEffect(() => setMounted(true), []);

  return (
    <aside className="fixed left-0 top-0 h-screen w-[260px] bg-[var(--bg-secondary)] border-r border-[var(--border)] flex flex-col z-50">
      {/* Brand */}
      <div className="px-5 py-5 border-b border-[var(--border)] flex items-center justify-between gap-3">
        <Link href="/" className="flex items-center gap-3 group">
          <div className="w-9 h-9 bg-[var(--primary-dark)] border border-[var(--primary)] rounded-lg flex items-center justify-center text-[var(--accent)] font-display font-bold text-lg">
            FP
          </div>
          <div className="flex flex-col">
            <span className="font-display text-lg font-bold tracking-tight text-[var(--text-primary)]">
              FairPay
            </span>
            <span className="text-[11px] font-mono text-[var(--text-muted)]">
              Milestone Escrow
            </span>
          </div>
        </Link>
        {mounted && (
          <span
            className="flex items-center gap-1.5 text-[11px] font-mono text-[var(--text-muted)]"
            title={backendOnline ? "API connected" : "Using local preview data"}
          >
            <span
              className={`w-2 h-2 rounded-full ${
                backendOnline ? "bg-[var(--primary-light)]" : "bg-[var(--warning)]"
              }`}
            />
            {backendOnline ? "Live" : "Local"}
          </span>
        )}
      </div>

      {/* Identity */}
      <div className="px-5 py-4 border-b border-[var(--border)]">
        {!mounted ? (
          <div className="h-9 rounded-lg bg-[var(--bg-elevated)] animate-pulse" />
        ) : isConnected && address ? (
          <div className="flex flex-col gap-2">
            <span className="text-[11px] font-mono font-medium uppercase tracking-wider text-[var(--text-muted)]">
              Connected Account
            </span>
            <WalletButton />
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            <span className="text-[11px] font-mono font-medium uppercase tracking-wider text-[var(--text-muted)]">
              Sign In (Zero Gas)
            </span>
            <WalletButton />
          </div>
        )}
      </div>

      {/* Navigation */}
      <nav className="flex-1 py-4 px-3 space-y-1 overflow-y-auto">
        {NAVIGATION.map((item) => {
          const isActive = pathname === item.href;
          return (
            <React.Fragment key={item.href}>
              {item.section && (
                <div className="px-3 pt-3 pb-1 text-[11px] font-mono font-medium uppercase tracking-wider text-[var(--text-muted)]">
                  {item.section}
                </div>
              )}
              <Link
                href={item.href}
                className={`flex items-center justify-between px-3 py-2.5 rounded-lg text-sm font-medium transition-colors ${
                  isActive
                    ? "bg-[var(--primary-dark)] text-[var(--text-primary)] border-l-2 border-[var(--accent)]"
                    : item.accent
                    ? "text-[var(--accent)] hover:bg-[var(--bg-elevated)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)] hover:bg-[var(--bg-elevated)]"
                }`}
              >
                <span>{item.label}</span>
                {item.accent && (
                  <span className="text-[10px] font-mono uppercase px-1.5 py-0.5 rounded bg-[var(--accent)]/15 text-[var(--accent)]">
                    Beta
                  </span>
                )}
              </Link>
            </React.Fragment>
          );
        })}
      </nav>
    </aside>
  );
}
