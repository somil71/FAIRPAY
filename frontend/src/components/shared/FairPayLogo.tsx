import React from "react";

interface FairPayLogoProps {
  size?: number;
  showWordmark?: boolean;
  subtitle?: string;
}

/**
 * Curated FairPay Brand Mark:
 * Two interlocking ledger rails forming a balanced escrow fulcrum ("F" + "P")
 * with a settlement release node.
 */
export function FairPayLogo({
  size = 36,
  showWordmark = true,
  subtitle = "Milestone Escrow",
}: FairPayLogoProps) {
  return (
    <div className="inline-flex items-center gap-3 select-none">
      <svg
        width={size}
        height={size}
        viewBox="0 0 40 40"
        fill="none"
        xmlns="http://www.w3.org/2000/svg"
        aria-hidden="true"
        className="shrink-0"
      >
        {/* Outer architectural vault frame */}
        <rect
          x="1.5"
          y="1.5"
          width="37"
          height="37"
          rx="9"
          fill="#142C35"
          stroke="#34748A"
          strokeWidth="1.5"
        />
        {/* Upper ledger rail (Client lock) */}
        <path
          d="M11 12.5H27.5C28.8807 12.5 30 13.6193 30 15V15.5C30 16.8807 28.8807 18 27.5 18H16V29"
          stroke="#9EC2CF"
          strokeWidth="2.6"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        {/* Lower ledger rail (Developer release) */}
        <path
          d="M11 21.5H22.5"
          stroke="#34748A"
          strokeWidth="2.6"
          strokeLinecap="round"
        />
        {/* Vertical anchor */}
        <path
          d="M11 12.5V29"
          stroke="#E6ECEF"
          strokeWidth="2.6"
          strokeLinecap="round"
        />
        {/* Settlement node */}
        <circle cx="27" cy="25.5" r="3" fill="#1B7F4B" stroke="#E6ECEF" strokeWidth="1.2" />
      </svg>

      {showWordmark && (
        <div className="flex flex-col leading-none">
          <span className="font-display text-lg font-bold tracking-tight text-[var(--heading-color)]">
            Fair<span className="text-[#9EC2CF]">Pay</span>
          </span>
          {subtitle && (
            <span className="text-[11px] font-mono text-[var(--text-secondary)] mt-0.5">
              {subtitle}
            </span>
          )}
        </div>
      )}
    </div>
  );
}
