"use client";
import React, { useState } from "react";
import Link from "next/link";
import { useAuth } from "@/hooks/useAuth";

export default function LogoutPage() {
  const { logout } = useAuth();
  const [done, setDone] = useState(false);

  const handleSignOutAll = async () => {
    await logout();
    if (typeof window !== "undefined") {
      localStorage.clear();
    }
    setDone(true);
  };

  return (
    <div className="max-w-lg mx-auto flex flex-col gap-6 py-8">
      <div className="card flex flex-col gap-5">
        <h1 className="text-2xl font-bold">Sign Out of FairPay</h1>
        {done ? (
          <div className="flex flex-col gap-4">
            <p className="text-sm text-[#1B7F4B] font-semibold">
              ✓ You have been signed out and local session state has been cleared.
            </p>
            <Link href="/" className="btn-primary w-fit">Return Home</Link>
          </div>
        ) : (
          <>
            <p className="text-sm text-[var(--text-secondary)]">
              Signing out clears your session cookie and disconnects your wallet. Any active on-chain escrow contracts remain safely locked on-chain.
            </p>
            <div className="flex flex-wrap gap-3">
              <button type="button" onClick={handleSignOutAll} className="btn-danger">
                Sign Out All Devices
              </button>
              <Link href="/dashboard" className="btn-secondary">
                Cancel
              </Link>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
