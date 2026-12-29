import Link from "next/link";

export default function NotFound() {
  return (
    <div className="max-w-lg mx-auto py-16">
      <div className="card flex flex-col gap-4">
        <span className="badge badge--pending w-fit">◷ 404 · Page Not Found</span>
        <h1 className="text-3xl font-bold">We could not find that page.</h1>
        <p className="text-sm text-[var(--text-secondary)]">
          Check the URL for typos, or return to the homepage or Live Sandbox.
        </p>
        <div className="flex flex-wrap gap-3">
          <Link href="/" className="btn-primary">Return Home</Link>
          <Link href="/sandbox" className="btn-secondary">Open Sandbox</Link>
        </div>
      </div>
    </div>
  );
}
