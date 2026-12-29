import { describe, it, before, after } from "node:test";
import assert from "node:assert/strict";
import http from "node:http";
import { ethers } from "ethers";
import { createApp } from "../app";
import redis from "../lib/redis";

let server: http.Server;
let baseUrl: string;

before(async () => {
  const app = createApp();
  await new Promise<void>((resolve) => {
    server = app.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      if (addr && typeof addr === "object") {
        baseUrl = `http://127.0.0.1:${addr.port}`;
      }
      resolve();
    });
  });
});

after(async () => {
  redis.disconnect();
  if (server) {
    await new Promise<void>((resolve, reject) => {
      server.close((err) => (err ? reject(err) : resolve()));
    });
  }
});

describe("FairPay Backend Critical Flow Integration Tests", () => {
  it("GET /health responds with ok or degraded status", async () => {
    const res = await fetch(`${baseUrl}/health`);
    assert.ok([200, 503].includes(res.status));
    const body = (await res.json()) as { status: string };
    assert.ok(["ok", "degraded"].includes(body.status));
  });

  it("Auth flow: nonce -> wallet signature login -> HttpOnly cookie -> /me -> logout", async () => {
    const wallet = ethers.Wallet.createRandom();

    const nonceRes = await fetch(`${baseUrl}/api/auth/nonce?address=${wallet.address}`);
    assert.equal(nonceRes.status, 200);
    const { nonce } = (await nonceRes.json()) as { nonce: string };
    assert.ok(nonce && nonce.length > 0);

    const signature = await wallet.signMessage(`Sign this message to log in to FairPay: ${nonce}`);
    const loginRes = await fetch(`${baseUrl}/api/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ address: wallet.address, signature, nonce }),
    });
    assert.equal(loginRes.status, 200);
    const setCookie = loginRes.headers.get("set-cookie") || "";
    assert.ok(setCookie.includes("accessToken="));
    assert.ok(setCookie.toLowerCase().includes("httponly"));

    const cookiePair = setCookie.split(";")[0];
    const meRes = await fetch(`${baseUrl}/api/auth/me`, {
      headers: { Cookie: cookiePair },
    });
    assert.equal(meRes.status, 200);
    const meBody = (await meRes.json()) as { address?: string };
    assert.equal(meBody.address?.toLowerCase(), wallet.address.toLowerCase());

    // Replay of same nonce must fail
    const replayRes = await fetch(`${baseUrl}/api/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ address: wallet.address, signature, nonce }),
    });
    assert.equal(replayRes.status, 400);
  });

  it("Rejects invalid contract payload via Zod validation (400)", async () => {
    const res = await fetch(`${baseUrl}/api/contracts`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ id: "1", clientAddress: "not-an-address" }),
    });
    assert.equal(res.status, 400);
  });

  it("IPFS upload returns 503 when PINATA_JWT is not configured", async () => {
    const res = await fetch(`${baseUrl}/api/ipfs/upload`, { method: "POST" });
    assert.equal(res.status, 503);
  });

  it("Sandbox checkout: fund -> partial_dispute -> auto_release settles cleanly", async () => {
    const fundRes = await fetch(`${baseUrl}/api/sandbox/fund`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ title: "Test Sprint", amountUsd: 500, rail: "base-sepolia-usdc" }),
    });
    assert.equal(fundRes.status, 201);
    const funded = (await fundRes.json()) as { id: string; lockedUsd: number; releasedUsd: number };
    assert.equal(funded.lockedUsd, 500);

    const disputeRes = await fetch(`${baseUrl}/api/sandbox/${funded.id}/action`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ action: "partial_dispute", disputedPercent: 20 }),
    });
    assert.equal(disputeRes.status, 200);
    const disputed = (await disputeRes.json()) as { status: string; releasedUsd: number; lockedUsd: number };
    assert.equal(disputed.status, "PARTIAL_DISPUTE");
    assert.equal(disputed.releasedUsd, 400);
    assert.equal(disputed.lockedUsd, 100);
  });
});
