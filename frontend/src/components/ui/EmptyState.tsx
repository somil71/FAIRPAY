import Link from "next/link";

interface EmptyStateProps {
  title: string;
  description: string;
  actionLabel?: string;
  actionHref?: string;
}

export function EmptyState({ title, description, actionLabel, actionHref }: EmptyStateProps) {
  return (
    <div className="card flex flex-col items-start gap-4 border-dashed border-[var(--border-light)]">
      <h3 className="text-xl font-bold text-[var(--text-primary)]">{title}</h3>
      <p className="prose-measure text-sm text-[var(--text-secondary)]">{description}</p>
      {actionLabel && actionHref && (
        <Link href={actionHref} className="btn-primary mt-1">
          {actionLabel}
        </Link>
      )}
    </div>
  );
}
