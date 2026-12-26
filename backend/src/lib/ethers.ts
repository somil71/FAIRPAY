import { ethers } from "ethers";
import dotenv from "dotenv";
dotenv.config();

const rpcUrl = process.env.RPC_URL || process.env.NEXT_PUBLIC_SEPOLIA_RPC_URL;
const provider = rpcUrl ? new ethers.JsonRpcProvider(rpcUrl) : new ethers.JsonRpcProvider("http://127.0.0.1:8545");

const rawKey = process.env.VERIFIER_PRIVATE_KEY;
const hasValidKey = Boolean(rawKey && /^(0x)?[0-9a-fA-F]{64}$/.test(rawKey));
const verifierWallet = hasValidKey ? new ethers.Wallet(rawKey!, provider) : null;
const signerOrProvider: ethers.ContractRunner = verifierWallet ?? provider;

const escrowAbi = [
  "function autoVerifyMilestone(uint256 contractId, uint256 milestoneIndex, bytes32 commitHash) external",
  "function releaseByDefault(uint256 contractId, uint256 milestoneIndex) external",
  "event ContractCreated(uint256 indexed contractId, address indexed client, address indexed freelancer, uint256 totalAmount, address paymentToken)",
  "event MilestoneSubmitted(uint256 indexed contractId, uint256 indexed milestoneIndex, bytes32 deliverableHash)",
  "event MilestoneReleased(uint256 indexed contractId, uint256 indexed milestoneIndex, uint256 amount)",
  "event DisputeRaised(uint256 indexed contractId, uint256 indexed milestoneIndex, address raisedBy, uint256 disputedBps)",
  "event DisputeResolved(uint256 indexed contractId, uint256 indexed milestoneIndex, address arbitrator, uint256 freelancerBps)",
  "event ContractCancelled(uint256 indexed contractId, uint256 refundAmount)",
];

export const escrowAddress = process.env.NEXT_PUBLIC_FAIRPAY_ESCROW_ADDRESS || ethers.ZeroAddress;
export const escrowContract = new ethers.Contract(escrowAddress, escrowAbi, signerOrProvider);

const repAbi = [
  "function mintCredential(address to, tuple(address counterparty, uint8 workType, uint256 paymentTier, bool completedOnTime, bool hadDispute, bool disputeResolvedFairly, uint256 contractId, uint256 mintedAt) data) external returns (uint256)",
];

export const reputationContract = new ethers.Contract(
  process.env.NEXT_PUBLIC_REPUTATION_NFT_ADDRESS || ethers.ZeroAddress,
  repAbi,
  signerOrProvider
);

export { provider, verifierWallet };
