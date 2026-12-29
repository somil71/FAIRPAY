"use client";
import { useState, useEffect } from "react";
import { useAccount, useConnect } from "wagmi";
import { useAuth } from "@/hooks/useAuth";
import { useGaslessWrite } from "@/hooks/useGaslessWrite";

export default function WalletButton() {
  const [mounted, setMounted] = useState(false);
  const { address, isConnected } = useAccount();
  const { connect, connectors } = useConnect();
  const { login, logout, isAuthenticating, isAuthenticated } = useAuth();
  const { isGasSponsored } = useGaslessWrite();

  useEffect(() => setMounted(true), []);

  if (!mounted) {
    return (
      <div className="h-9 w-full rounded-lg bg-[var(--bg-elevated)] animate-pulse" aria-hidden="true" />
    );
  }

  if (isConnected && address) {
    if (!isAuthenticated) {
      return (
        <button
          type="button"
          onClick={login}
          disabled={isAuthenticating}
          className="btn-primary w-full py-2 px-4 text-xs"
        >
          {isAuthenticating ? "Signing In..." : "Verify Session"}
        </button>
      );
    }

    return (
      <div className="flex items-center justify-between gap-2 w-full">
        <div className="flex items-center gap-2 min-w-0">
          <span className="w-2 h-2 rounded-full bg-[var(--primary-light)] shrink-0" />
          <span className="font-mono text-xs font-medium text-[var(--text-primary)] truncate">
            {address.slice(0, 6)}…{address.slice(-4)}
          </span>
          {isGasSponsored && (
            <span className="badge badge--released text-[10px] px-2 py-0.5">Gas Free</span>
          )}
        </div>
        <button
          type="button"
          onClick={logout}
          className="btn-secondary py-1.5 px-2.5 text-xs"
          title="Sign Out"
        >
          Exit
        </button>
      </div>
    );
  }

  const smartWalletConnector = connectors.find((c) => c.id === "coinbaseWalletSDK") || connectors[0];
  const browserConnector = connectors.find((c) => c.id === "injected") || connectors[1] || connectors[0];

  return (
    <div className="grid grid-cols-2 gap-2 w-full">
      <button
        type="button"
        onClick={() => smartWalletConnector && connect({ connector: smartWalletConnector })}
        className="btn-primary py-2 px-3 text-xs w-full"
        title="Sign in with Passkey (no extension, gas sponsored)"
      >
        Passkey
      </button>
      {browserConnector && browserConnector.id !== smartWalletConnector?.id && (
        <button
          type="button"
          onClick={() => connect({ connector: browserConnector })}
          className="btn-secondary py-2 px-3 text-xs w-full"
        >
          Wallet
        </button>
      )}
    </div>
  );
}
