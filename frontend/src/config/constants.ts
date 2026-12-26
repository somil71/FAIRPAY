export const addresses = {
  FairPayEscrow: process.env.NEXT_PUBLIC_FAIRPAY_ESCROW_ADDRESS || "0x0000000000000000000000000000000000000000",
  ReputationNFT: process.env.NEXT_PUBLIC_REPUTATION_NFT_ADDRESS || "0x0000000000000000000000000000000000000000",
  ArbitrationPool: process.env.NEXT_PUBLIC_ARBITRATION_POOL_ADDRESS || "0x0000000000000000000000000000000000000000",
};

export const PAYMENT_TOKENS: Record<number, { symbol: string; address: `0x${string}`; decimals: number }[]> = {
  // Base Mainnet
  8453: [
    { symbol: "USDC", address: "0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913", decimals: 6 },
    { symbol: "ETH",  address: "0x0000000000000000000000000000000000000000", decimals: 18 },
  ],
  // Base Sepolia
  84532: [
    { symbol: "USDC", address: "0x036CbD53842c5426634e7929541eC2318f3dCF7e", decimals: 6 },
    { symbol: "ETH",  address: "0x0000000000000000000000000000000000000000", decimals: 18 },
  ],
  // Arbitrum One
  42161: [
    { symbol: "USDC", address: "0xaf88d065e77c8cC2239327C5EDb3A432268e5831", decimals: 6 },
    { symbol: "ETH",  address: "0x0000000000000000000000000000000000000000", decimals: 18 },
  ],
  // Sepolia
  11155111: [
    { symbol: "USDC", address: "0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238", decimals: 6 },
    { symbol: "ETH",  address: "0x0000000000000000000000000000000000000000", decimals: 18 },
  ],
};
