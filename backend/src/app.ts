import express from "express";
import cors from "cors";
import dotenv from "dotenv";
import helmet from "helmet";
import cookieParser from "cookie-parser";

dotenv.config();

import contractsRouter from "./routes/contracts";
import milestonesRouter from "./routes/milestones";
import disputesRouter from "./routes/disputes";
import reputationRouter from "./routes/reputation";
import jobsRouter from "./routes/jobs";
import githubWebhookRouter from "./routes/webhooks/github";
import healthRouter from "./routes/health";
import authRouter from "./routes/auth";
import usersRouter from "./routes/users";
import ipfsRouter from "./routes/ipfs";
import priceRouter from "./routes/price";
import sandboxRouter from "./routes/sandbox";
import crypto from "node:crypto";
import { rateLimiter, authRateLimiter } from "./middleware/rateLimiter";
import { logInfo } from "./lib/logger";
import { recordLatency, getLatencyStats } from "./lib/metrics";

export function createApp() {
  const app = express();

  app.use(helmet());
  app.use(cors({
    origin: process.env.CORS_ORIGIN ?? "http://localhost:3000",
    methods: ["GET", "POST", "PUT", "DELETE", "PATCH", "OPTIONS"],
    allowedHeaders: ["Content-Type", "Authorization", "x-wallet-address", "Idempotency-Key"],
    credentials: true,
  }));
  app.use(express.json());
  app.use(cookieParser());

  // Structured request logging, correlation trace ID & p95 latency tracking (Task 27, 28, 32)
  app.use((req, res, next) => {
    const traceId = (req.headers["x-request-id"] as string) || crypto.randomUUID();
    res.setHeader("X-Request-Id", traceId);
    const start = process.hrtime.bigint();
    res.on("finish", () => {
      const durationMs = Number(process.hrtime.bigint() - start) / 1_000_000;
      recordLatency(durationMs);
      logInfo("http_request", {
        traceId,
        method: req.method,
        path: req.path,
        status: res.statusCode,
        durationMs: Math.round(durationMs * 100) / 100,
      });
    });
    next();
  });

  // Public / Health Routes
  app.get("/health/metrics", (_req, res) => {
    res.json({ latency: getLatencyStats() });
  });
  app.use("/health", healthRouter);
  app.use("/api/price", priceRouter);
  app.use("/api/reputation", reputationRouter);
  app.use("/api/jobs", jobsRouter);
  app.use("/api/sandbox", sandboxRouter);

  // Rate Limiter
  app.use(rateLimiter);

  // Protected / API Routes
  app.use("/api/auth", authRateLimiter, authRouter);
  app.use("/api/users", usersRouter);
  app.use("/api/contracts", contractsRouter);
  app.use("/api/milestones", milestonesRouter);
  app.use("/api/disputes", disputesRouter);
  app.use("/api/webhooks/github", githubWebhookRouter);
  app.use("/api/ipfs", ipfsRouter);

  return app;
}

const app = createApp();
export default app;
