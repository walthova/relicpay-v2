import { createPrivateKey, createPublicKey, sign, verify } from "node:crypto";
import { utils } from "@coral-xyz/anchor";
import { getAssociatedTokenAddressSync, TOKEN_PROGRAM_ID } from "@solana/spl-token";
import {
  AccountInfo, Ed25519Program, Keypair, PublicKey, SYSVAR_INSTRUCTIONS_PUBKEY, TransactionInstruction,
} from "@solana/web3.js";

export const CHANNEL_PROGRAM = new PublicKey("CHNLxYvVA28MJP9PrFuDXccuoGXAx7jBacfLEkahyGsX");
export const RELICPAY = new PublicKey("5GPVYpyzdosbzWcdttcCdziJVqUCCARf98J857C3T6Gi");
export const EVENT_AUTHORITY = pda(CHANNEL_PROGRAM, "event_authority");
export const TREASURY = new PublicKey(Buffer.from("beef".repeat(16), "hex"));
export const ata = (mint: PublicKey, owner: PublicKey) => getAssociatedTokenAddressSync(mint, owner, true);
const bs58 = utils.bytes.bs58;

export function pda(program: PublicKey, seed: string, ...keys: Buffer[]) {
  return PublicKey.findProgramAddressSync([Buffer.from(seed), ...keys], program)[0];
}

export function u64(value: bigint) {
  const bytes = Buffer.alloc(8);
  bytes.writeBigUInt64LE(value);
  return bytes;
}

export function channelAddress(payer: PublicKey, merchant: PublicKey, mint: PublicKey, signer: PublicKey, salt: bigint, slot: bigint) {
  return pda(CHANNEL_PROGRAM, "channel", ...[payer, merchant, mint, signer].map(key => key.toBuffer()), u64(salt), u64(slot));
}

export function decodeChannel(info: AccountInfo<Buffer> | null) {
  if (!info || !info.owner.equals(CHANNEL_PROGRAM) || info.data.length !== 256 || info.data[0] !== 1 || info.data[1] !== 1) {
    throw new Error("Invalid payment channel");
  }
  const { data } = info;
  const key = (offset: number) => new PublicKey(data.subarray(offset, offset + 32));
  return {
    status: data[3], deposit: data.readBigUInt64LE(12), settled: data.readBigUInt64LE(20),
    payer: key(88), merchant: key(120), signer: key(152), mint: key(184), rentPayer: key(216),
    openSlot: data.readBigUInt64LE(248),
  };
}

export type SignedVoucher = {
  voucher: { channelId: string; cumulativeAmount: string; expiresAt?: string };
  signer: string;
  signature: string;
  signatureType: "ed25519";
};

export function voucherBytes(channel: PublicKey, amount: bigint, expiry = BigInt(0)) {
  const expires = Buffer.alloc(8);
  expires.writeBigInt64LE(expiry);
  return Buffer.concat([Buffer.from([0x56, 1]), channel.toBuffer(), u64(amount), expires]);
}

export function signVoucher(channelId: PublicKey, amount: bigint, signer: Keypair): SignedVoucher {
  const key = createPrivateKey({
    key: Buffer.concat([Buffer.from("302e020100300506032b657004220420", "hex"), signer.secretKey.subarray(0, 32)]),
    format: "der", type: "pkcs8",
  });
  return {
    voucher: { channelId: channelId.toBase58(), cumulativeAmount: amount.toString() },
    signer: signer.publicKey.toBase58(),
    signature: bs58.encode(sign(null, voucherBytes(channelId, amount), key)),
    signatureType: "ed25519",
  };
}

export function verifyVoucher(proof: SignedVoucher, channel: PublicKey, authorized: PublicKey, now = Math.floor(Date.now() / 1000)) {
  if (proof.signatureType !== "ed25519" || proof.signer !== authorized.toBase58()
    || proof.voucher.channelId !== channel.toBase58() || !/^[1-9][0-9]{0,19}$/.test(proof.voucher.cumulativeAmount)
    || typeof proof.voucher.cumulativeAmount !== "string") throw new Error("Voucher binding mismatch");
  const amount = BigInt(proof.voucher.cumulativeAmount);
  const expiry = proof.voucher.expiresAt === undefined ? 0 : Date.parse(proof.voucher.expiresAt) / 1000;
  if (proof.voucher.expiresAt !== undefined && (!Number.isSafeInteger(expiry) || expiry <= now)) {
    throw new Error("Voucher is expired or has an invalid timestamp");
  }
  const bytes = voucherBytes(channel, amount, BigInt(expiry));
  const signature = bs58.decode(proof.signature);
  const key = createPublicKey({
    key: Buffer.concat([Buffer.from("302a300506032b6570032100", "hex"), authorized.toBuffer()]),
    format: "der", type: "spki",
  });
  if (signature.length !== 64 || !verify(null, bytes, key, signature)) throw new Error("Invalid voucher signature");
  return { amount, bytes, signature };
}

export function closeInstructions(channel: PublicKey, state: ReturnType<typeof decodeChannel>, voucher?: SignedVoucher) {
  const { mint, merchant, payer, signer, rentPayer } = state;
  const proof = voucher && verifyVoucher(voucher, channel, signer);
  const closing = state.status === 2;
  const meta = (pubkey: PublicKey, isWritable = false, isSigner = false) => ({ pubkey, isWritable, isSigner });
  const settleAndSeal = new TransactionInstruction({
    programId: CHANNEL_PROGRAM, data: Buffer.from([4, closing && proof ? 1 : 0]),
    keys: [meta(merchant, false, true), meta(channel, true), meta(SYSVAR_INSTRUCTIONS_PUBKEY)],
  });
  const distribute = new TransactionInstruction({
    programId: CHANNEL_PROGRAM, data: Buffer.from([7, 0, 0, 0, 0]), keys: [
      meta(channel, true), meta(payer, true), meta(rentPayer, true), meta(ata(mint, channel), true),
      meta(ata(mint, payer), true), meta(ata(mint, merchant), true), meta(ata(mint, TREASURY), true),
      meta(mint), meta(TOKEN_PROGRAM_ID), meta(EVENT_AUTHORITY), meta(CHANNEL_PROGRAM),
    ],
  });
  const settle = new TransactionInstruction({
    programId: CHANNEL_PROGRAM, data: Buffer.from([2]),
    keys: [meta(channel, true), meta(SYSVAR_INSTRUCTIONS_PUBKEY)],
  });
  if (!proof) return [settleAndSeal, distribute];
  const verify = Ed25519Program.createInstructionWithPublicKey({
    publicKey: signer.toBytes(), message: proof.bytes, signature: proof.signature,
  });
  if (closing) return [verify, settleAndSeal, distribute];
  // Pay the merchant before sealing so the local validator's legacy SPL Token never sees a Batch CPI.
  return [verify, settle, distribute, settleAndSeal, distribute];
}
