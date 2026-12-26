import { useState } from "react";
import { addresses } from "../config/constants";
import ABI from "../config/abis";
import { parseEther } from "viem";
import { useGaslessWrite } from "./useGaslessWrite";

export function useDispute() {
  const { writeAsync, isGasSponsored } = useGaslessWrite();
  const [loading, setLoading] = useState(false);

  const raiseDispute = async (contractId: number, index: number, bps: number) => {
    setLoading(true);
    try {
      return await writeAsync({
        address: addresses.FairPayEscrow as `0x${string}`,
        abi: ABI.FairPayEscrow,
        functionName: "raiseDispute",
        args: [BigInt(contractId), BigInt(index), BigInt(bps)],
        value: parseEther("0.01")
      });
    } finally { setLoading(false); }
  };

  const acknowledge = async (contractId: number, index: number) => {
    setLoading(true);
    try {
      return await writeAsync({
        address: addresses.FairPayEscrow as `0x${string}`,
        abi: ABI.FairPayEscrow,
        functionName: "acknowledgeRuling",
        args: [BigInt(contractId), BigInt(index)]
      });
    } finally { setLoading(false); }
  };

  return { raiseDispute, acknowledge, loading, isGasSponsored };
}
