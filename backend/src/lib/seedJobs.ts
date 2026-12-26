import { PrismaClient } from "@prisma/client";

const prisma = new PrismaClient();

async function main() {
  console.log("Seeding demo jobs...");

  const demoJobs = [
    {
      clientAddress: "0x123c456d789e012f345a678b901c234d567e890f",
      title: "Full Stack DeFi Dashboard",
      description: "Looking for a developer to build a comprehensive dashboard for tracking yield farming positions and portfolio value across multiple chains.",
      workType: "dev",
      category: "Development",
      skills: ["Next.js", "TypeScript", "wagmi", "viem"],
      budgetWei: "5000000000000000000",
      bondWei: "20000000000000000",
      budgetMin: 5000,
      budgetMax: 10000,
      milestoneCount: 4,
      deadline: "7 days",
      status: "OPEN",
    },
    {
      clientAddress: "0xabc88888d789e012f345a678b901c234d567e000",
      title: "Smart Contract Audit (Solidity)",
      description: "Need a security review for a set of lending protocol contracts. Focused on reentrancy and logic vulnerabilities.",
      workType: "audit",
      category: "Security",
      skills: ["Solidity", "Hardhat", "Security"],
      budgetWei: "4000000000000000000",
      bondWei: "20000000000000000",
      budgetMin: 3000,
      budgetMax: 8000,
      milestoneCount: 3,
      deadline: "14 days",
      status: "OPEN",
    },
    {
      clientAddress: "0x987f654e321d098c765b432a109f876e543d210c",
      title: "UX/UI Design for NFT Marketplace",
      description: "Seeking a designer to create high-fidelity mockups and a prototype for a niche NFT marketplace focusing on digital art.",
      workType: "design",
      category: "Design",
      skills: ["Figma", "UI/UX", "Branding"],
      budgetWei: "2500000000000000000",
      bondWei: "10000000000000000",
      budgetMin: 2000,
      budgetMax: 4500,
      milestoneCount: 5,
      deadline: "10 days",
      status: "OPEN",
    },
    {
      clientAddress: "0x555a444b333c222d111e000f999a888b777c666d",
      title: "Technical Writing - Protocol Docs",
      description: "Documentation update for a ZK-rollup protocol. Need clear explanations of the architecture and API references.",
      workType: "dev",
      category: "Writing",
      skills: ["Technical Writing", "ZK", "Documentation"],
      budgetWei: "1500000000000000000",
      bondWei: "10000000000000000",
      budgetMin: 1500,
      budgetMax: 3000,
      milestoneCount: 2,
      deadline: "5 days",
      status: "OPEN",
    }
  ];

  for (const job of demoJobs) {
    await prisma.user.upsert({
      where: { address: job.clientAddress },
      update: {},
      create: {
        address: job.clientAddress,
        role: "CLIENT",
      },
    });
    const createdJob = await prisma.job.create({
      data: job,
    });
    console.log(`Created job: ${createdJob.title}`);
  }

  console.log("Seeding complete.");
}

main()
  .catch((e) => {
    console.error(e);
    process.exit(1);
  })
  .finally(async () => {
    await prisma.$disconnect();
  });
