import assert from "node:assert/strict";
import { Ed25519Program, Keypair, PublicKey, SYSVAR_INSTRUCTIONS_PUBKEY } from "@solana/web3.js";
import { CHANNEL_PROGRAM, closeInstructions, RELICPAY, signVoucher, verifyVoucher, voucherBytes } from "../scripts/metered-inference/channel";
import { startInference } from "../scripts/metered-inference/http";

describe("Metered inference", () => {
  const key = () => Keypair.generate().publicKey;
  const agent = Keypair.generate();

  it("signs the upstream 50-byte voucher and binds the amount, channel and signer", () => {
    const channel = new PublicKey(new Uint8Array(32).fill(42));
    const amount = BigInt(1250);
    assert.equal(voucherBytes(channel, amount).toString("hex"), "5601" + "2a".repeat(32) + "e204000000000000" + "00".repeat(8));
    const proof = signVoucher(channel, amount, agent);
    assert.equal(verifyVoucher(proof, channel, agent.publicKey).amount, amount);
    assert.throws(() => verifyVoucher({ ...proof, voucher: { ...proof.voucher, cumulativeAmount: "1251" } }, channel, agent.publicKey));
    assert.throws(() => verifyVoucher(proof, key(), agent.publicKey));
    assert.throws(() => verifyVoucher(proof, channel, key()));
  });

  it("uses the payee-signed cooperative close for a voucher during forced-close grace", () => {
    const channel = key();
    const state = {
      status: 2, deposit: BigInt(2000), settled: BigInt(0), openSlot: BigInt(0),
      mint: key(), merchant: key(), payer: key(), rentPayer: key(), signer: agent.publicKey,
    };
    const voucher = signVoucher(channel, BigInt(1000), agent);
    const [verify, seal, distribute] = closeInstructions(channel, state, voucher);
    assert(verify.programId.equals(Ed25519Program.programId));
    assert(seal.programId.equals(CHANNEL_PROGRAM));
    assert.deepEqual([...seal.data], [4, 1]);
    assert.deepEqual(seal.keys, [
      { pubkey: state.merchant, isSigner: true, isWritable: false },
      { pubkey: channel, isSigner: false, isWritable: true },
      { pubkey: SYSVAR_INSTRUCTIONS_PUBKEY, isSigner: false, isWritable: false },
    ]);
    assert.equal(distribute.data[0], 7);
    assert.deepEqual(closeInstructions(channel, { ...state, status: 0 }, voucher).slice(1)
      .map(ix => [...ix.data]), [[2], [7, 0, 0, 0, 0], [4, 0], [7, 0, 0, 0, 0]]);
  });

  it("charges once, rejects invalid proofs before inference, and stops new vouchers on revocation", async () => {
    const channel = key(), mandate = key(), owner = key(), merchant = key(), mint = key();
    const price = BigInt(1000);
    const data = Buffer.alloc(256);
    data.set([1, 1]);
    data.writeBigUInt64LE(price * BigInt(2), 12);
    for (const [i, address] of [mandate, merchant, agent.publicKey, mint].entries()) data.set(address.toBuffer(), 88 + i * 32);
    const expiresAt = { isZero: () => true };
    const record = { owner, agent: agent.publicKey, revoked: false, expiresAt };
    const protocolAccount = { owner: RELICPAY, data: Buffer.alloc(0) };
    let paid = false;
    let calls = 0;
    const program = {
      provider: { connection: { rpcEndpoint: "http://127.0.0.1:8899", getMultipleAccountsInfoAndContext: async () => ({
        value: [{ owner: CHANNEL_PROGRAM, data }, protocolAccount, protocolAccount],
      }) } },
      coder: { accounts: { decode: (name: string) => name === "agentMandate" ? record : { generation: "1" } } },
      account: { bnplAgreement: { fetchNullable: async () => ({
        state: { completed: {} }, merchantWithdrawn: paid, usdcMint: mint, merchant, totalPrice: price,
      }) } },
    };
    const server = await startInference({
      program: program as any, owner, merchant, mint, price,
      sessions: [{ channel, mandate, owner, signer: agent.publicKey, generation: "1" }],
      infer: async text => { calls++; return { text, inferenceMs: 1 }; },
    });
    async function post(path: string, headers: Record<string, string> = {}) {
      const response = await fetch(server.url + "/infer/" + path, {
        method: "POST", headers, body: JSON.stringify({ prompt: "Hello" }),
      });
      return { status: response.status, body: await response.json(), headers: response.headers };
    }
    try {
      const discovery = await post("session");
      assert.equal(discovery.status, 402);
      assert.match(discovery.headers.get("WWW-Authenticate")!, /method="solana", intent="session"/);
      const { id, method, intent } = discovery.body;
      const send = (amount: bigint, signer = agent) => post("session", {
        Authorization: "Payment " + Buffer.from(JSON.stringify({ id, method, intent, payload: {
          action: "voucher", voucher: signVoucher(channel, amount, signer),
        } })).toString("base64url"),
      });
      assert.equal((await send(price, Keypair.generate())).status, 402);
      assert.equal((await send(price * BigInt(2))).status, 402, "cannot skip a cumulative increment");
      assert.equal(calls, 0);
      const simultaneous = await Promise.all([send(price), send(price)]);
      assert.deepEqual(simultaneous.map(result => result.status).sort(), [200, 402]);
      record.revoked = true;
      assert.equal((await send(price * BigInt(2))).status, 402);
      assert.equal(calls, 1);
      const order = await post("per-call");
      assert.equal(order.status, 402);
      const headers = { "X-RelicPay-Order": order.body.order };
      assert.equal((await post("per-call", headers)).status, 402);
      paid = true;
      assert.equal((await post("per-call", headers)).status, 200);
      assert.equal((await post("per-call", headers)).status, 402);
      assert.equal(calls, 2);
    } finally {
      await server.close();
    }
  });
});
