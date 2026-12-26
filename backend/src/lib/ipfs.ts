import FormData from "form-data";
import fetch from "node-fetch";

const PINATA_JWT = process.env.PINATA_JWT || "";
const PINATA_GATEWAY = process.env.PINATA_GATEWAY || "gateway.pinata.cloud";

export interface IpfsUploadResult {
  cid: string;
  url: string;
  size?: number;
}

export async function uploadBufferToIPFS(
  buffer: Buffer,
  filename: string,
  contentType = "application/octet-stream"
): Promise<IpfsUploadResult> {
  if (!PINATA_JWT) {
    throw new Error("PINATA_JWT is not configured");
  }

  const formData = new FormData();
  formData.append("file", buffer, { filename, contentType });
  formData.append("pinataMetadata", JSON.stringify({ name: `fairpay-${Date.now()}-${filename}` }));
  formData.append("pinataOptions", JSON.stringify({ cidVersion: 1 }));

  const response = await fetch("https://api.pinata.cloud/pinning/pinFileToIPFS", {
    method: "POST",
    headers: {
      Authorization: `Bearer ${PINATA_JWT}`,
      ...formData.getHeaders(),
    },
    body: formData,
  });

  if (!response.ok) {
    const errText = await response.text();
    throw new Error(`Pinata upload failed (${response.status}): ${errText}`);
  }

  const data = (await response.json()) as { IpfsHash: string; PinSize: number };
  return {
    cid: data.IpfsHash,
    url: `https://${PINATA_GATEWAY}/ipfs/${data.IpfsHash}`,
    size: data.PinSize,
  };
}
