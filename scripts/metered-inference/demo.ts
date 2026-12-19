import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { closeSync, mkdtempSync, openSync } from "node:fs";
import { resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { AnchorProvider, BN, Idl, Program, Wallet } from "@coral-xyz/anchor";
import {
  createAssociatedTokenAccountInstruction, createInitializeMintInstruction, createMintToInstruction, getAccount,
  MINT_SIZE, TOKEN_PROGRAM_ID,
} from "@solana/spl-token";
import {
  Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, SystemProgram, Transaction, TransactionInstruction,
} from "@solana/web3.js";
import idl from "../../target/idl/relicpay.json";
import type { Relicpay } from "../../target/types/relicpay";
import { ata, channelAddress, CHANNEL_PROGRAM, closeInstructions, decodeChannel, EVENT_AUTHORITY, pda, RELICPAY, signVoucher, TREASURY } from "./channel";
import { startInference, startModel } from "./http";

const rpc = "http://127.0.0.1:18989";
const price = BigInt(1000);
const samples = 10;
const perCallPrompt = "What is the capital of France? Answer in one word.";
const rentFor = (connection: Connection, key: PublicKey) => connection.getBalance(key, "confirmed");
const bn = (value: bigint | number) => new BN(value.toString());

async function run(connection: Connection, faucet: Keypair) {
  const [owner, agent, merchant] = Array.from({ length: 3 }, () => Keypair.generate());
  const provider = new AnchorProvider(connection, new Wallet(faucet), {
    commitment: "confirmed", preflightCommitment: "confirmed",
  });
  const program = new Program<Relicpay>(idl as Idl as Relicpay, provider);
  const programConfig = pda(RELICPAY, "protocol_config");
  const mandate = pda(RELICPAY, "agent_mandate", owner.publicKey.toBuffer(), agent.publicKey.toBuffer());
  const generationPda = pda(RELICPAY, "mandate_generation", mandate.toBuffer());
  async function confirm(signature: string) {
    const deadline = Date.now() + 15_000;
    while (Date.now() < deadline) {
      const { value: [status] } = await connection.getSignatureStatuses([signature]);
      if (status?.confirmationStatus === "confirmed" || status?.confirmationStatus === "finalized") {
        assert.equal(status.err, null);
        return;
      }
      await delay(25);
    }
    throw new Error(`Transaction did not confirm: ${signature}`);
  }
  await confirm(await connection.requestAirdrop(faucet.publicKey, 10 * LAMPORTS_PER_SOL));

  async function send(signers: Keypair | Keypair[], ...instructions: TransactionInstruction[]) {
    const start = performance.now();
    const keys = Array.isArray(signers) ? signers : [signers];
    const blockhash = await connection.getLatestBlockhash("confirmed");
    const tx = new Transaction({ ...blockhash, feePayer: keys[0].publicKey }).add(...instructions);
    tx.sign(...keys);
    const signature = await connection.sendRawTransaction(tx.serialize(), { preflightCommitment: "confirmed" });
    await confirm(signature);
    const ms = performance.now() - start;
    const transaction = await connection.getTransaction(signature, { commitment: "confirmed" });
    assert(transaction?.meta);
    return { ms, fee: transaction.meta.fee };
  }
  await send(faucet, ...[owner, agent, merchant].map(key => SystemProgram.transfer({
    fromPubkey: faucet.publicKey, toPubkey: key.publicKey, lamports: LAMPORTS_PER_SOL,
  })));
  const [programData] = PublicKey.findProgramAddressSync([RELICPAY.toBuffer()],
    new PublicKey("BPFLoaderUpgradeab1e11111111111111111111111"));
  await send(faucet, await program.methods.initProtocolConfig().accountsPartial({
    config: programConfig, authority: faucet.publicKey, upgradeAuthority: faucet.publicKey, programData,
  }).instruction());
  const setTvlCap = async (cap: number) => send(faucet, await program.methods.updateRiskLimits(bn(0), bn(cap))
    .accountsPartial({ config: programConfig, authority: faucet.publicKey }).instruction());
  const currentTvl = async () => (await program.account.protocolConfig.fetch(programConfig, "confirmed")).currentTvl.toNumber();
  await setTvlCap(19_000);
  const mintKey = Keypair.generate();
  const mint = mintKey.publicKey;
  await send([faucet, mintKey], SystemProgram.createAccount({
    fromPubkey: faucet.publicKey, newAccountPubkey: mint,
    lamports: await connection.getMinimumBalanceForRentExemption(MINT_SIZE), space: MINT_SIZE, programId: TOKEN_PROGRAM_ID,
  }), createInitializeMintInstruction(mint, 6, faucet.publicKey, null));
  const accounts = { mandate, owner: owner.publicKey, agent: agent.publicKey, merchant: merchant.publicKey,
    mint, channelProgram: CHANNEL_PROGRAM, protocolConfig: programConfig };
  const ownerUsdc = ata(mint, owner.publicKey);
  const merchantUsdc = ata(mint, merchant.publicKey);
  await send(faucet, ...[owner.publicKey, merchant.publicKey, TREASURY].map(key =>
    createAssociatedTokenAccountInstruction(faucet.publicKey, ata(mint, key), key, mint),
  ), createMintToInstruction(mint, ownerUsdc, faucet.publicKey, 100_000));
  const mandateUsdc = ata(mint, mandate);
  const mandateLimits = (periodCap: number) => ({
    perPurchaseCap: bn(15_000), periodCap: bn(periodCap), periodSeconds: bn(3600), maxPurchasesPerPeriod: 50,
    approvalThreshold: bn(15_000), expiresAt: bn(0), delegatedAllowance: bn(100_000), allowedMerchants: [merchant.publicKey],
  });
  await send(owner, await program.methods.createAgentMandate(mandateLimits(19_000))
    .accountsPartial({ ...accounts, ownerUsdc }).instruction());
  const generation = (await program.account.mandateGeneration.fetch(generationPda, "confirmed")).generation.toString();
  const channelMinimumRent = await connection.getMinimumBalanceForRentExemption(256);

  async function channelOpen(amount: number, salt: number) {
    const slot = await connection.getSlot("confirmed");
    const channel = channelAddress(mandate, merchant.publicKey, mint, agent.publicKey, BigInt(salt), BigInt(slot));
    const channelUsdc = ata(mint, channel);
    const channelTvl = pda(RELICPAY, "channel_tvl", channel.toBuffer());
    const keys = { ...accounts, ownerUsdc, mandateUsdc, channel, channelUsdc, channelTvl, eventAuthority: EVENT_AUTHORITY };
    const instruction = await program.methods.openAgentChannel(bn(amount), bn(salt), bn(slot)).accountsPartial(keys).instruction();
    // The older local validator uses the pre-SIMD rent formula. Upstream open is prefund-tolerant.
    const prefund = SystemProgram.transfer({ fromPubkey: agent.publicKey, toPubkey: channel, lamports: channelMinimumRent });
    return { channel, channelUsdc, instructions: [prefund, instruction], keys };
  }

  const primary = await channelOpen(14_000, 1);
  const open = await send(agent, ...primary.instructions);
  const secondary = await channelOpen(4_000, 2);
  await send(agent, ...secondary.instructions);
  await send(agent, await program.methods.topUpAgentChannel(bn(1_000)).accountsPartial(secondary.keys).instruction());
  const topUp = await program.methods.topUpAgentChannel(bn(1)).accountsPartial(primary.keys).instruction();
  await assert.rejects(send(agent, topUp), /AgentPeriodCapExceeded/);
  await assert.rejects(send(agent, ...(await channelOpen(1_000, 3)).instructions), /AgentPeriodCapExceeded/);
  const funded = await program.account.agentMandate.fetch(mandate, "confirmed");
  assert.equal(funded.periodSpent.toString(), "19000");
  assert.equal(funded.periodPurchases, 3);
  assert.equal((await getAccount(connection, primary.channelUsdc, "confirmed")).amount, BigInt(14_000));
  assert.equal((await getAccount(connection, secondary.channelUsdc, "confirmed")).amount, BigInt(5_000));
  const channelRent = await rentFor(connection, primary.channel);
  const escrowRent = await rentFor(connection, primary.channelUsdc);
  const vaultRent = await rentFor(connection, mandateUsdc);
  const tvlReceiptRent = await rentFor(connection, primary.keys.channelTvl);
  assert.equal(await currentTvl(), 19_000);
  const release = async (keys: typeof primary.keys) => program.methods.releaseAgentChannelTvl()
    .accountsPartial({ ...keys, rentPayer: agent.publicKey }).instruction();

  await send(owner, await program.methods.updateAgentMandate(mandateLimits(40_000))
    .accountsPartial({ ...accounts, ownerUsdc }).instruction());
  await assert.rejects(send(agent, ...(await channelOpen(1, 5)).instructions), /TvlCapExceeded/);
  await assert.rejects(send(agent, topUp), /TvlCapExceeded/);
  await assert.rejects(send(merchant, await release(primary.keys)), /PaymentChannelNotDistributed/);
  assert.equal(await currentTvl(), 19_000);
  await assert.rejects(send(agent, await program.methods.topUpAgentChannel(bn(1001))
    .accountsPartial(primary.keys).instruction()), /AgentPurchaseCapExceeded/);
  await setTvlCap(20_000);

  const model = await startModel(process.env.RELIC_PYTHON ?? "python3", process.env.RELIC_MODEL!,
    process.env.RELIC_DEVICE ?? "cuda");
  const service = await startInference({
    program, owner: owner.publicKey, merchant: merchant.publicKey, mint, price, infer: model.infer,
    sessions: [primary, secondary].map(({ channel }) => ({ channel, mandate, owner: owner.publicKey, signer: agent.publicKey, generation })),
  }).catch(error => { model.close(); throw error; });
  try {
    const post = async (path: string, headers: Record<string, string> = {}) => {
      const result = await fetch(service.url + "/infer/" + path, {
        method: "POST", headers: { "Content-Type": "application/json", ...headers }, body: JSON.stringify({ prompt: perCallPrompt }),
      });
      return { status: result.status, body: await result.json() };
    };
    const baseline = [];
    const sessions = [];
    let example = "";
    const challenge = await post("session");
    assert.equal(challenge.status, 402);
    const { id, method, intent } = challenge.body;
    const authorization = (voucher: ReturnType<typeof signVoucher>) => ({
      Authorization: "Payment " + Buffer.from(JSON.stringify({ id, method, intent, payload: { action: "voucher", voucher } })).toString("base64url"),
    });
    for (let i = 1; i <= samples; i++) {
      const start = performance.now();
      const challenge = await post("per-call");
      assert.equal(challenge.status, 402);
      const order: string = challenge.body.order;
      const header = { "X-RelicPay-Order": order };
      const agreement = pda(RELICPAY, "agreement", owner.publicKey.toBuffer(), Buffer.from(order));
      const escrowUsdc = pda(RELICPAY, "escrow", agreement.toBuffer());
      const steps = [await send(agent, await program.methods.agentCreateAgreement(bn(price), 2, bn(1), order, "Metered inference")
        .accountsPartial({ ...accounts, agreement, escrowUsdc, usdcMint: mint, ownerUsdc }).instruction())];
      if (i === 1) assert.equal((await post("per-call", header)).status, 402, "first installment cannot unlock inference");
      const agreementState = await program.account.bnplAgreement.fetch(agreement, "confirmed");
      const due = agreementState.startTime.toNumber() + 1;
      const deadline = Date.now() + 15_000;
      while (((await connection.getBlockTime(await connection.getSlot("confirmed"))) ?? 0) < due) {
        assert(Date.now() < deadline, "waiting for the second installment");
        await delay(50);
      }
      steps.push(await send(owner, await program.methods.payInstallment().accountsPartial({
        ...accounts, agreement, escrowUsdc, buyer: owner.publicKey, buyerUsdc: ownerUsdc,
      }).instruction()));
      steps.push(await send(merchant, await program.methods.merchantWithdraw().accountsPartial({
        ...accounts, agreement, escrowUsdc, merchantUsdc,
      }).instruction()));
      const result = await post("per-call", header);
      assert.equal(result.status, 200, JSON.stringify(result.body));
      const endToEndMs = performance.now() - start;
      assert.equal((await post("per-call", header)).status, 402, "per-call replay");
      const rent = await rentFor(connection, agreement) + await rentFor(connection, escrowUsdc);
      const cleanup = await send(owner, await program.methods.closeAgreement().accountsPartial({
        agreement, escrowUsdc, buyer: owner.publicKey,
      }).instruction());
      baseline.push({ endToEndMs, verifyMs: result.body.verificationMs, modelMs: result.body.inferenceMs, fees: steps.reduce((sum, step) => sum + step.fee, 0), cleanupFee: cleanup.fee, rent });

      const sessionStart = performance.now();
      const proof = signVoucher(primary.channel, price * BigInt(i), agent);
      const inferred = await post("session", authorization(proof));
      assert.equal(inferred.status, 200, JSON.stringify(inferred.body));
      sessions.push({ endToEndMs: performance.now() - sessionStart, verifyMs: inferred.body.verificationMs, modelMs: inferred.body.inferenceMs });
      example = inferred.body.text;
      assert.equal((await post("session", authorization(proof))).status, 402, "voucher replay");
    }
    assert.equal((await getAccount(connection, merchantUsdc, "confirmed")).amount, price * BigInt(samples));
    const lastVoucher = signVoucher(primary.channel, price * BigInt(samples), agent);
    await send(owner, await program.methods.revokeAgentMandate().accountsPartial({ ...accounts, ownerUsdc }).instruction());
    await assert.rejects(send(agent, ...(await channelOpen(1_000, 4)).instructions), /MandateRevoked/);
    await assert.rejects(send(agent, topUp), /MandateRevoked/);
    const laterVoucher = signVoucher(primary.channel, price * BigInt(samples + 1), agent);
    const revoked = await post("session", authorization(laterVoucher));
    assert.equal(revoked.status, 402);
    assert.match(revoked.body.error, /Mandate is no longer active/);
    await send(owner, await program.methods.closeAgentMandate().accountsPartial(accounts).instruction());
    await send(owner, await program.methods.requestAgentChannelClose().accountsPartial(secondary.keys).instruction());
    const state = async (channel: PublicKey) => decodeChannel(await connection.getAccountInfo(channel, "confirmed"));
    const closing = await state(secondary.channel);
    assert.equal(closing.status, 2);
    const closingVoucher = signVoucher(secondary.channel, closing.deposit, agent);
    const closingPreview = await connection.simulateTransaction(
      new Transaction().add(...closeInstructions(secondary.channel, closing, closingVoucher)), [merchant],
    );
    assert.equal(closingPreview.value.err, null, `merchant can settle a voucher during forced-close grace: ${closingPreview.value.logs?.join("\n")}`);
    const preview = await connection.simulateTransaction(
      new Transaction().add(...closeInstructions(primary.channel, await state(primary.channel), laterVoucher)), [merchant],
    );
    assert.equal(preview.value.err, null, `upstream still accepts an in-cap signature made after revoke: ${preview.value.logs?.join("\n")}`);
    const settlement = await send(merchant, ...closeInstructions(primary.channel, await state(primary.channel), lastVoucher));
    await send(merchant, ...closeInstructions(secondary.channel, closing));
    assert.equal(await currentTvl(), 19_000, "upstream distribution alone does not release TVL");
    assert.equal(await rentFor(connection, primary.channelUsdc), 0);
    const refund = await send(owner, await release(primary.keys),
      await program.methods.recoverAgentChannelRefund().accountsPartial(primary.keys).instruction());
    assert.equal(await currentTvl(), 5_000, "release restores headroom for the full deposited ceiling");
    assert.equal(await rentFor(connection, primary.keys.channelTvl), 0);
    await assert.rejects(send(merchant, await release(primary.keys)), /AccountNotInitialized/);
    assert.equal(await currentTvl(), 5_000, "a second release cannot free TVL reserved for another channel");
    await send(merchant, await release(secondary.keys));
    assert.equal(await currentTvl(), 0);
    assert.equal((await getAccount(connection, mandateUsdc, "confirmed")).amount, BigInt(0));
    assert.equal((await getAccount(connection, merchantUsdc, "confirmed")).amount, price * BigInt(samples * 2));
    assert.equal((await getAccount(connection, ownerUsdc, "confirmed")).amount, BigInt(100_000) - price * BigInt(samples * 2));

    const median = (values: number[]) => {
      const sorted = [...values].sort((left, right) => left - right);
      return Number(((sorted[4] + sorted[5]) / 2).toFixed(2));
    };
    const timings = (rows: typeof sessions) => ({
      endToEndMedianMs: median(rows.map(row => row.endToEndMs)),
      paymentVerificationMedianMs: median(rows.map(row => row.verifyMs)),
      inferenceMedianMs: median(rows.map(row => row.modelMs)),
    });
    console.log(JSON.stringify({
      model: model.modelInfo, example, samplesPerPath: samples, mockUsdcPerCall: "0.001000",
      perCall: { ...timings(baseline), fees: baseline.reduce((sum, row) => sum + row.fees, 0),
        closeFees: baseline.reduce((sum, row) => sum + row.cleanupFee, 0), rentPerAgreementAndEscrow: baseline[0].rent },
      session: { ...timings(sessions), open, settlement, refund, vaultRent, escrowRent, channelRent, tvlReceiptRent,
        channelRentStillLocked: await rentFor(connection, primary.channel), fees: open.fee + settlement.fee + refund.fee },
      checks: ["19,000 total ceiling across two funded channels; third open and top-up rejected",
        "per-channel cap blocks top-up after raising period cap",
        "protocol TVL cap blocks opens and top-ups; only terminal channels release full ceiling, exactly once",
        "revoke blocks open, top-up, and new HTTP vouchers; a new in-cap voucher still simulates upstream",
        "a full-deposit voucher can settle during forced-close grace (simulation)",
        "existing voucher settles; owner can request close and recover funds even after mandate deletion",
        "initial 402, partial installment and replays rejected; exact merchant and owner token balances"],
    }, null, 2));
  } finally {
    await service.close();
    model.close();
  }
}

async function main() {
  assert(process.env.RELIC_MODEL, "Set RELIC_MODEL to a local model directory");
  assert(process.env.RELIC_CHANNEL_SO, "Set RELIC_CHANNEL_SO to the pinned localnet payment_channels.so");
  const root = resolve(__dirname, "../..");
  const faucet = Keypair.generate();
  const dir = mkdtempSync(resolve(root, "target/metered-localnet-"));
  const log = openSync(resolve(dir, "validator.log"), "w");
  const validator = spawn("solana-test-validator", [
    "--ledger", dir, "--bind-address", "127.0.0.1", "--rpc-port", "18989", "--faucet-port", "18987",
    "--gossip-port", "18988", "--dynamic-port-range", "19100-19150", "--quiet",
    "--upgradeable-program", RELICPAY.toBase58(), resolve(root, "target/deploy/relicpay.so"), faucet.publicKey.toBase58(),
    "--bpf-program", CHANNEL_PROGRAM.toBase58(), resolve(process.env.RELIC_CHANNEL_SO),
  ], { stdio: ["ignore", log, log] });
  closeSync(log);
  let launchError: Error;
  validator.once("error", error => { launchError = error; });
  const stop = () => { validator.kill("SIGTERM"); };
  process.once("SIGINT", stop);
  process.once("SIGTERM", stop);
  try {
    const connection = new Connection(rpc, "confirmed");
    const deadline = Date.now() + 30_000;
    while (true) {
      if (launchError) throw launchError;
      assert(validator.exitCode === null && Date.now() < deadline, `Validator unavailable; see ${dir}/validator.log`);
      const programs = await connection.getMultipleAccountsInfo([RELICPAY, CHANNEL_PROGRAM]).catch(() => []);
      if (programs.length === 2 && programs.every(program => program?.executable)) break;
      await delay(200);
    }
    await run(connection, faucet);
  } finally {
    stop();
    process.removeListener("SIGINT", stop);
    process.removeListener("SIGTERM", stop);
  }
}

main().catch(error => { console.error(error); process.exitCode = 1; });
