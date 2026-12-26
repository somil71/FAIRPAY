import { ethers } from "ethers";
import prisma from "../lib/prisma";
import { escrowAddress, escrowContract, provider } from "../lib/ethers";

/**
 * Starts an idempotent on-chain event listener for FairPayEscrow so PostgreSQL
 * stays synchronized even if a client disconnects before hitting the REST API.
 */
export async function startEventIndexer() {
  if (!escrowAddress || escrowAddress === ethers.ZeroAddress) {
    console.warn("[EventIndexer] Skipping: NEXT_PUBLIC_FAIRPAY_ESCROW_ADDRESS is not set.");
    return;
  }

  const network = await provider.getNetwork();
  const chainId = Number(network.chainId);

  escrowContract.on(
    "ContractCreated",
    async (contractId: bigint, client: string, freelancer: string, totalAmount: bigint, paymentToken: string) => {
      const id = contractId.toString();
      const clientAddr = client.toLowerCase();
      const freelancerAddr = freelancer.toLowerCase();
      try {
        await prisma.user.upsert({
          where: { address: clientAddr },
          update: {},
          create: { address: clientAddr, role: "CLIENT" },
        });
        await prisma.user.upsert({
          where: { address: freelancerAddr },
          update: {},
          create: { address: freelancerAddr, role: "FREELANCER" },
        });
        await prisma.contract.upsert({
          where: { id },
          update: { status: "ACTIVE" },
          create: {
            id,
            chainId,
            clientAddress: clientAddr,
            freelancerAddress: freelancerAddr,
            totalAmount: totalAmount.toString(),
            paymentToken: paymentToken.toLowerCase(),
            status: "ACTIVE",
          },
        });
      } catch (err) {
        console.error(`[EventIndexer] ContractCreated(${id}) error:`, err);
      }
    }
  );

  escrowContract.on("MilestoneSubmitted", async (contractId: bigint, milestoneIndex: bigint, deliverableHash: string) => {
    const id = contractId.toString();
    const index = Number(milestoneIndex);
    try {
      await prisma.milestone.updateMany({
        where: { contractId: id, index },
        data: {
          status: "SUBMITTED",
          deliverableHash,
          submittedAt: new Date(),
          windowDeadline: new Date(Date.now() + 48 * 3600 * 1000),
        },
      });
    } catch (err) {
      console.error(`[EventIndexer] MilestoneSubmitted(${id}, ${index}) error:`, err);
    }
  });

  escrowContract.on("MilestoneReleased", async (contractId: bigint, milestoneIndex: bigint) => {
    const id = contractId.toString();
    const index = Number(milestoneIndex);
    try {
      await prisma.milestone.updateMany({
        where: { contractId: id, index },
        data: { status: "RELEASED", releasedAt: new Date() },
      });
    } catch (err) {
      console.error(`[EventIndexer] MilestoneReleased(${id}, ${index}) error:`, err);
    }
  });

  escrowContract.on("DisputeRaised", async (contractId: bigint, milestoneIndex: bigint, raisedBy: string, disputedBps: bigint) => {
    const id = contractId.toString();
    const index = Number(milestoneIndex);
    const bps = Number(disputedBps);
    try {
      await prisma.milestone.updateMany({
        where: { contractId: id, index },
        data: { status: bps < 10000 ? "PARTIAL_DISPUTE" : "IN_DISPUTE" },
      });
      await prisma.contract.updateMany({
        where: { id },
        data: { status: "DISPUTED" },
      });
      const existing = await prisma.dispute.findFirst({ where: { contractId: id, milestoneIndex: index } });
      if (!existing) {
        await prisma.dispute.create({
          data: {
            contractId: id,
            milestoneIndex: index,
            raisedBy: raisedBy.toLowerCase(),
            disputedBps: bps,
          },
        });
      }
    } catch (err) {
      console.error(`[EventIndexer] DisputeRaised(${id}, ${index}) error:`, err);
    }
  });

  escrowContract.on("DisputeResolved", async (contractId: bigint, milestoneIndex: bigint, arbitrator: string, freelancerBps: bigint) => {
    const id = contractId.toString();
    const index = Number(milestoneIndex);
    try {
      await prisma.dispute.updateMany({
        where: { contractId: id, milestoneIndex: index },
        data: {
          arbitratorAddress: arbitrator.toLowerCase(),
          freelancerAwardBps: Number(freelancerBps),
          resolvedAt: new Date(),
        },
      });
    } catch (err) {
      console.error(`[EventIndexer] DisputeResolved(${id}, ${index}) error:`, err);
    }
  });

  escrowContract.on("ContractCancelled", async (contractId: bigint) => {
    const id = contractId.toString();
    try {
      await prisma.contract.updateMany({
        where: { id },
        data: { status: "CANCELLED" },
      });
    } catch (err) {
      console.error(`[EventIndexer] ContractCancelled(${id}) error:`, err);
    }
  });

  console.log(`[EventIndexer] Listening to FairPayEscrow at ${escrowAddress} on chain ${chainId}`);
}
