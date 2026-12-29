import { logError } from "./logger";

const MAX_SAMPLES = 500;
const samples: number[] = [];
const P95_ALERT_MS = Number(process.env.P95_ALERT_MS || 500);

export function recordLatency(durationMs: number) {
  samples.push(durationMs);
  if (samples.length > MAX_SAMPLES) {
    samples.shift();
  }
  const stats = getLatencyStats();
  if (samples.length >= 20 && stats.p95Ms > P95_ALERT_MS) {
    logError("p95_latency_alert", undefined, {
      p95Ms: stats.p95Ms,
      thresholdMs: P95_ALERT_MS,
      sampleCount: stats.count,
    });
  }
}

export function getLatencyStats() {
  if (samples.length === 0) {
    return { count: 0, p50Ms: 0, p95Ms: 0, p99Ms: 0 };
  }
  const sorted = [...samples].sort((a, b) => a - b);
  const pick = (q: number) => sorted[Math.min(sorted.length - 1, Math.floor(q * (sorted.length - 1)))];
  return {
    count: sorted.length,
    p50Ms: Math.round(pick(0.5) * 100) / 100,
    p95Ms: Math.round(pick(0.95) * 100) / 100,
    p99Ms: Math.round(pick(0.99) * 100) / 100,
  };
}
