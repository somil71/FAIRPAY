import { createConfig, http } from 'wagmi';
import { base, baseSepolia, arbitrum, sepolia } from 'wagmi/chains';
import { coinbaseWallet, injected, walletConnect, metaMask } from 'wagmi/connectors';

const appUrl = process.env.NEXT_PUBLIC_APP_URL || 'http://localhost:3000';
const projectId = process.env.NEXT_PUBLIC_WALLETCONNECT_PROJECT_ID || '00000000000000000000000000000000';

export const config = createConfig({
  chains: [base, baseSepolia, arbitrum, sepolia],
  connectors: [
    coinbaseWallet({
      appName: 'FairPay',
      appLogoUrl: `${appUrl}/favicon.ico`,
      preference: 'smartWalletOnly',
    }),
    injected(),
    metaMask(),
    walletConnect({
      projectId,
      metadata: {
        name:        'FairPay',
        description: 'Decentralized freelance escrow protocol',
        url:         appUrl,
        icons:       [`${appUrl}/favicon.ico`],
      },
    }),
  ],
  transports: {
    [base.id]:        http(process.env.NEXT_PUBLIC_BASE_RPC_URL),
    [baseSepolia.id]: http(process.env.NEXT_PUBLIC_BASE_SEPOLIA_RPC_URL),
    [arbitrum.id]:    http(process.env.NEXT_PUBLIC_ARBITRUM_RPC_URL),
    [sepolia.id]:     http(process.env.NEXT_PUBLIC_RPC_URL),
  },
});

export const SEPOLIA_CHAIN_ID = sepolia.id;
export const DEFAULT_CHAIN_ID = Number(process.env.NEXT_PUBLIC_DEFAULT_CHAIN_ID || base.id);
export const PAYMASTER_URL = process.env.NEXT_PUBLIC_PAYMASTER_URL || '';
