"use client";
import React from "react";
import Link from "next/link";
import WalletButton from "@/components/layout/WalletButton";

export default function LoginPage() {
  return (
    <div className="max-w-xl mx-auto flex flex-col gap-8 py-4">
      <header className="flex flex-col gap-2">
        <span className="badge badge--active w-fit">● Sign In</span>
        <h1 className="text-3xl font-bold">Sign In to FairPay</h1>
        <p className="text-sm text-[var(--text-secondary)]">
          Use a Passkey first for zero-gas signing without browser extensions, or connect an existing browser wallet.
        </p>
      </header>

      <section className="card flex flex-col gap-5">
        <h2 className="text-lg font-bold">1. Passkey (Recommended) or Wallet</h2>
        <WalletButton />
        <p className="text-xs text-[var(--text-secondary)]">
          Signing in asks for a cryptographic signature of a one-time nonce—it never moves funds and costs zero gas.
        </p>
      </section>

      <section className="card flex flex-col gap-3">
        <h2 className="text-base font-bold">Recovery &amp; Access Help</h2>
        <ul className="space-y-2 text-sm text-[var(--text-secondary)]">
          <li>• <strong>Lost Passkey device:</strong> Recover via your synced iCloud Keychain / Google Password Manager passkey backup.</li>
          <li>• <strong>Browser wallet not detected:</strong> Unlock MetaMask/Rabby and refresh, or use Passkey instead.</li>
          <li>• <strong>Session expired:</strong> Click <em>Verify Session</em> to issue a fresh 1-hour HttpOnly session cookie.</li>
        </ul>
        <Link href="/help" className="text-sm font-semibold underline w-fit">
          Contact Support →
        </Link>
      </section>
    </div>
  );
}
