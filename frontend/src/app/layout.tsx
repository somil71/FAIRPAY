import type { Metadata } from 'next';
import { Inter, IBM_Plex_Mono, Playfair_Display } from 'next/font/google';
import './globals.css';
import { Providers } from './providers';
import MainLayout from '@/components/layout/MainLayout';
import { WalletInitializer } from '@/components/shared/WalletInitializer';

const inter = Inter({ subsets: ['latin'], variable: '--font-inter', display: 'swap' });
const ibmMono = IBM_Plex_Mono({ subsets: ['latin'], weight: ['400', '500', '600'], variable: '--font-ibm-mono', display: 'swap' });
const playfair = Playfair_Display({ subsets: ['latin'], weight: ['600', '700'], variable: '--font-playfair', display: 'swap' });

const appUrl = process.env.NEXT_PUBLIC_APP_URL || 'http://localhost:3000';

export const metadata: Metadata = {
  metadataBase: new URL(appUrl),
  title: {
    default: 'FairPay — Milestone Escrow & Settlement',
    template: '%s | FairPay',
  },
  description: 'Milestone-based escrow with partial disputes, automatic 48h release, and concurrent verification—zero gas prompts for users.',
  icons: {
    icon: '/icon.svg',
  },
  openGraph: {
    title: 'FairPay — Milestone Escrow & Settlement',
    description: 'Clear, anti-ghosting milestone escrow with partial disputes and concurrent verification.',
    url: appUrl,
    siteName: 'FairPay',
    type: 'website',
  },
  twitter: {
    card: 'summary_large_image',
    title: 'FairPay — Milestone Escrow & Settlement',
    description: 'Clear, anti-ghosting milestone escrow with partial disputes and concurrent verification.',
  },
};

export default function RootLayout({
  children,
}: {
  children: React.ReactNode;
}) {
  return (
    <html lang="en" className={`dark scroll-smooth ${inter.variable} ${ibmMono.variable} ${playfair.variable}`}>
      <body className="min-h-screen bg-[var(--bg-primary)] text-[var(--text-primary)] antialiased overflow-x-hidden selection:bg-[var(--primary-dark)] selection:text-[var(--text-primary)]">
        <Providers>
          <WalletInitializer />
          <MainLayout>
            <div className="fade-group">
              {children}
            </div>
          </MainLayout>
        </Providers>
      </body>
    </html>
  );
}
