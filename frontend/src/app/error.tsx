"use client";
import Link from "next/link";

export default function GlobalError({
  error,
  reset,
}: {
  error: Error & { digest?: string };
  reset: () => void;
}) {
  return (
    <div className="max-w-lg mx-auto py-16">
      <div role="alert" className="card flex flex-col gap-4 border-[var(--dispute)]">
        <span className="badge badge--disputed w-fit">⚠ Unexpected Error</span>
        <h1 className="text-2xl font-bold">Something went wrong loading this view.</h1>
        <p className="text-sm text-[var(--text-secondary)]">
          {error?.message || "An unexpected client error occurred."} Try reloading this section or check Help &amp; Status.
        </p>
        <div className="flex flex-wrap gap-3">
          <button type="button" onClick={reset} className="btn-primary">Try Again</button>
          <Link href="/help" className="btn-secondary">Help &amp; Status</Link>
        </div>
      </div>
    </div>
  );
}
