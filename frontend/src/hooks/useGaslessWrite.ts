import { useAccount, useChainId, useWriteContract } from "wagmi";
import { useCapabilities, useSendCalls } from "wagmi/experimental";
import { encodeFunctionData, type Abi } from "viem";
import { PAYMASTER_URL } from "@/config/wagmi";

interface GaslessWriteParams {
  address: `0x${string}`;
  abi: Abi | readonly unknown[];
  functionName: string;
  args?: readonly unknown[];
  value?: bigint;
}

/**
 * Executes a contract write using EIP-5792 Paymaster gas sponsorship when
 * supported by the connected Smart Wallet (e.g. Passkey / Coinbase Smart Wallet)
 * and configured via NEXT_PUBLIC_PAYMASTER_URL. Falls back to standard
 * writeContractAsync for traditional EOA wallets.
 */
export function useGaslessWrite() {
  const { address } = useAccount();
  const chainId = useChainId();
  const { writeContractAsync } = useWriteContract();
  const { sendCallsAsync } = useSendCalls();
  const { data: availableCapabilities } = useCapabilities({ account: address });

  const chainCaps = availableCapabilities?.[chainId] as
    | { paymasterService?: { supported?: boolean } }
    | undefined;
  const isPaymasterSupported = Boolean(chainCaps?.paymasterService?.supported && PAYMASTER_URL);

  const writeAsync = async ({
    address: contractAddress,
    abi,
    functionName,
    args = [],
    value,
  }: GaslessWriteParams): Promise<string> => {
    if (isPaymasterSupported) {
      const data = encodeFunctionData({
        abi: abi as Abi,
        functionName,
        args,
      });

      const result = await sendCallsAsync({
        calls: [
          {
            to: contractAddress,
            data,
            ...(value !== undefined ? { value } : {}),
          },
        ],
        capabilities: {
          paymasterService: {
            url: PAYMASTER_URL,
          },
        },
      });
      return result.id;
    }

    return writeContractAsync({
      address: contractAddress,
      abi: abi as Abi,
      functionName,
      args,
      ...(value !== undefined ? { value } : {}),
    });
  };

  return {
    writeAsync,
    isGasSponsored: isPaymasterSupported,
  };
}
