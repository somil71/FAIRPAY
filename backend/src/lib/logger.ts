const REDACT_KEYS = new Set([
  "authorization",
  "cookie",
  "set-cookie",
  "password",
  "secret",
  "token",
  "accesstoken",
  "refreshtoken",
  "jwt",
  "privatekey",
  "verifier_private_key",
  "pinata_jwt",
  "signature",
]);

function redact(value: unknown, depth = 0): unknown {
  if (depth > 4 || value === null || value === undefined) return value;
  if (Array.isArray(value)) return value.map((item) => redact(item, depth + 1));
  if (typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value as Record<string, unknown>)) {
      if (REDACT_KEYS.has(k.toLowerCase())) {
        out[k] = "[REDACTED]";
      } else {
        out[k] = redact(v, depth + 1);
      }
    }
    return out;
  }
  return value;
}

export function logInfo(event: string, meta?: Record<string, unknown>) {
  console.log(
    JSON.stringify({
      level: "info",
      ts: new Date().toISOString(),
      event,
      ...(meta ? (redact(meta) as Record<string, unknown>) : {}),
    })
  );
}

export function logError(event: string, err?: unknown, meta?: Record<string, unknown>) {
  const errorMessage = err instanceof Error ? err.message : err ? String(err) : undefined;
  console.error(
    JSON.stringify({
      level: "error",
      ts: new Date().toISOString(),
      event,
      ...(errorMessage ? { error: errorMessage } : {}),
      ...(meta ? (redact(meta) as Record<string, unknown>) : {}),
    })
  );
}
