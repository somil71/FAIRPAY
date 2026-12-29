import React from "react";

export function Skeleton({ className = "h-5 w-full" }: { className?: string }) {
  return (
    <div
      aria-hidden="true"
      className={`animate-pulse rounded-md bg-[var(--bg-elevated)] border border-[var(--border)] ${className}`}
    />
  );
}

export function CardSkeleton() {
  return (
    <div className="card flex flex-col gap-4" aria-busy="true">
      <Skeleton className="h-4 w-24" />
      <Skeleton className="h-7 w-3/4" />
      <Skeleton className="h-4 w-full" />
      <div className="flex justify-between pt-2">
        <Skeleton className="h-5 w-28" />
        <Skeleton className="h-9 w-28" />
      </div>
    </div>
  );
}
