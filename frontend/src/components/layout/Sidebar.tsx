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
}

const NAVIGATION: NavItem[] = [
  { label: "Home", href: "/", section: "Platform" },
  { label: "Live Sandbox", href: "/sandbox" },
  { label: "Onboarding", href: "/onboarding" },
  { label: "How It Works", href: "/how-it-works" },
  { label: "Pricing", href: "/pricing" },
  { label: "Security", href: "/security" },
  { label: "Dashboard", href: "/dashboard", section: "Workspace" },
  { label: "Contracts", href: "/contracts" },
  { label: "New Contract", href: "/create" },
  { label: "Jobs & Arbitration", href: "/jobs" },
  { label: "Dispute Queue", href: "/arbitrate" },
  { label: "Profile", href: "/profile", section: "Account" },
  { label: "Settings", href: "/settings" },
  { label: "Help & Status", href: "/help" },
];

export default function Sidebar() {
  const pathname = usePathname();
  const { address, isConnected } = useAccount();
  const backendOnline = useAppStore((s) => s.backendConnected);
  const [mounted, setMounted] = useState(false);
  const [isDark, setIsDark] = useState(true);

  useEffect(() => {
    setMounted(true);
    const saved = localStorage.getItem("fairpay-theme");
    const useDark = saved !== "light";
    document.documentElement.classList.toggle("dark", useDark);
    setIsDark(useDark);
  }, []);

  const toggleTheme = () => {
    const next = !isDark;
    setIsDark(next);
    document.documentElement.classList.toggle("dark", next);
    localStorage.setItem("fairpay-theme", next ? "dark" : "light");
  };

  return (
    <aside className="fixed left-0 top-0 h-screen w-[260px] bg-[#142C35] text-white border-r border-[#9EC2CF]/20 flex flex-col z-50">
      {/* Brand */}
      <div className="px-5 py-4 border-b border-[#9EC2CF]/20 flex items-center justify-between gap-3">
        <Link href="/" className="flex items-center gap-3 text-white">
          <div className="w-9 h-9 bg-[#34748A] border border-[#9EC2CF]/40 rounded-lg flex items-center justify-center text-white font-display font-bold text-lg">
            FP
          </div>
          <div className="flex flex-col">
            <span className="font-display text-lg font-bold tracking-tight text-white">
              FairPay
            </span>
            <span className="text-[11px] font-mono text-[#9EC2CF]">
              Milestone Escrow
            </span>
          </div>
        </Link>
        {mounted && (
          <span
            className="flex items-center gap-1.5 text-[11px] font-mono text-[#9EC2CF]"
            title={backendOnline ? "API connected" : "Local sandbox mode"}
          >
            <span
              className={`w-2 h-2 rounded-full ${
                backendOnline ? "bg-[#1B7F4B]" : "bg-[#F2EC5C]"
              }`}
            />
            {backendOnline ? "Live" : "Local"}
          </span>
        )}
      </div>

      {/* Identity */}
      <div className="px-5 py-3.5 border-b border-[#9EC2CF]/20">
        {!mounted ? (
          <div className="h-9 rounded-lg bg-white/10 animate-pulse" />
        ) : isConnected && address ? (
          <div className="flex flex-col gap-2">
            <span className="text-[11px] font-mono font-medium uppercase tracking-wider text-[#9EC2CF]">
              Signed In
            </span>
            <WalletButton />
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between">
              <span className="text-[11px] font-mono font-medium uppercase tracking-wider text-[#9EC2CF]">
                Account
              </span>
              <Link href="/login" className="text-[11px] font-mono text-[#9EC2CF] underline">
                Login Help
              </Link>
            </div>
            <WalletButton />
          </div>
        )}
      </div>

      {/* Navigation */}
      <nav className="flex-1 py-3 px-3 space-y-0.5 overflow-y-auto">
        {NAVIGATION.map((item) => {
          const isActive = pathname === item.href;
          return (
            <React.Fragment key={item.href}>
              {item.section && (
                <div className="px-3 pt-2.5 pb-1 text-[10px] font-mono font-semibold uppercase tracking-wider text-[#9EC2CF]/80">
                  {item.section}
                </div>
              )}
              <Link
                href={item.href}
                className={`flex items-center justify-between px-3 py-2 rounded-lg text-sm font-medium transition-colors ${
                  isActive
                    ? "bg-[#34748A] text-white border border-[#9EC2CF]/50"
                    : "text-[#E6ECEF]/85 hover:text-white hover:bg-white/10"
                }`}
              >
                <span>{item.label}</span>
              </Link>
            </React.Fragment>
          );
        })}
      </nav>

      {/* Theme Toggle */}
      <div className="px-4 py-3 border-t border-[#9EC2CF]/20">
        <button
          type="button"
          onClick={toggleTheme}
          className="w-full flex items-center justify-between px-3 py-2 rounded-lg text-xs font-mono text-[#9EC2CF] bg-white/5 hover:bg-white/10 transition-colors"
        >
          <span>{isDark ? "☾ Dark Mode" : "☀ Light Mode"}</span>
          <span className="text-[10px] uppercase tracking-wider opacity-80">Switch</span>
        </button>
      </div>
    </aside>
  );
}
