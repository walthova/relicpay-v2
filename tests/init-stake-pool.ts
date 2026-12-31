// init_stake_pool is a program-wide singleton. These tests use a fresh
// upgradeable validator so they do not depend on the frozen characterization
// suite, which still calls the instruction with a generated authority key.

import * as anchor from "@coral-xyz/anchor";
import { createMint } from "@solana/spl-token";
import { assert } from "chai";
import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import {
  Connection,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  SYSVAR_RENT_PUBKEY,
} from "@solana/web3.js";
import { TOKEN_PROGRAM_ID } from "@solana/spl-token";

const idl: anchor.Idl = require("../target/idl/relicpay.json");
const programId = new PublicKey(idl.address);
const programData = PublicKey.findProgramAddressSync(
  [programId.toBuffer()],
  new PublicKey("BPFLoaderUpgradeab1e11111111111111111111111"),
)[0];
const stakePool = PublicKey.findProgramAddressSync(
  [Buffer.from("stake_pool")],
  programId,
)[0];
const poolVault = PublicKey.findProgramAddressSync(
  [Buffer.from("pool_vault"), stakePool.toBuffer()],
  programId,
)[0];

describe("init_stake_pool upgrade-authority gate", () => {
  const payer = Keypair.generate();
  const attacker = Keypair.generate();
  const poolAuthority = Keypair.generate();
  let root: string;
  let validator: ReturnType<typeof spawn>;
  let connection: Connection;
  let program: anchor.Program<any>;
  let usdcMint: PublicKey;
  let wrongDecimalsMint: PublicKey;
  let stopped = false;
  let closed: Promise<void>;

  const initAccounts = (mint: PublicKey, authority: PublicKey, upgradeAuthority: PublicKey) => ({
    stakePool,
    poolVault,
    usdcMint: mint,
    authority,
    upgradeAuthority,
    programData,
    tokenProgram: TOKEN_PROGRAM_ID,
    systemProgram: SystemProgram.programId,
    rent: SYSVAR_RENT_PUBKEY,
  });

  before(async () => {
    root = await mkdtemp(join(tmpdir(), "relicpay-init-stake-pool-"));
    connection = new Connection("http://127.0.0.1:26999", "confirmed");
    validator = spawn("solana-test-validator", [
      "--ledger", join(root, "ledger"),
      "--rpc-port", "26999",
      "--faucet-port", "26901",
      "--gossip-port", "26902",
      "--dynamic-port-range", "27100-27150",
      "--mint", payer.publicKey.toBase58(),
      "--upgradeable-program", programId.toBase58(),
      resolve(__dirname, "../target/deploy/relicpay.so"),
      payer.publicKey.toBase58(),
      "--quiet",
    ], { stdio: ["ignore", "pipe", "pipe"] });

    let diagnostics = "";
    for (const stream of [validator.stdout, validator.stderr]) {
      stream?.setEncoding("utf8").on("data", (chunk) => {
        diagnostics = (diagnostics + chunk).slice(-4000);
      });
    }
    closed = new Promise<void>((done) => validator.once("close", () => {
      stopped = true;
      done();
    }));
    validator.on("error", (error) => { diagnostics += error.message; });

    const readyBy = Date.now() + 20_000;
    while (true) {
      const loaded = await connection.getMultipleAccountsInfo([payer.publicKey, programId])
        .catch(() => null);
      if (loaded?.[0] && loaded[1]?.executable) break;
      if (stopped || Date.now() > readyBy) {
        throw new Error(`init_stake_pool validator did not start: ${diagnostics}`);
      }
      await delay(200);
    }

    const provider = new anchor.AnchorProvider(connection, new anchor.Wallet(payer), {
      commitment: "confirmed",
      preflightCommitment: "confirmed",
    });
    program = new anchor.Program<any>(idl, provider);

    const latest = await connection.getLatestBlockhash();
    const sigs = await Promise.all([
      connection.requestAirdrop(attacker.publicKey, 2 * LAMPORTS_PER_SOL),
      connection.requestAirdrop(poolAuthority.publicKey, 2 * LAMPORTS_PER_SOL),
    ]);
    await Promise.all(
      sigs.map((sig) => connection.confirmTransaction({ signature: sig, ...latest }, "confirmed")),
    );

    usdcMint = await createMint(connection, payer, payer.publicKey, null, 6);
    wrongDecimalsMint = await createMint(connection, payer, payer.publicKey, null, 9);
  });

  after(async () => {
    connection?._rpcWebSocket?.setAutoReconnect?.(false);
    connection?._rpcWebSocket?.close?.();
    if (!stopped) validator?.kill("SIGTERM");
    if (closed) await closed;
    if (root) await rm(root, { recursive: true, force: true });
  });

  it("rejects init_stake_pool from anyone but the program upgrade authority", async () => {
    try {
      await program.methods
        .initStakePool()
        .accounts(initAccounts(usdcMint, attacker.publicKey, attacker.publicKey))
        .signers([attacker])
        .rpc();
      assert.fail("Expected Unauthorized");
    } catch (err: any) {
      assert.include(err.message, "Unauthorized");
    }
    const info = await connection.getAccountInfo(stakePool);
    assert.isNull(info, "a front-runner must not be able to create the singleton");
  });

  it("rejects init_stake_pool when the mint does not have 6 decimals", async () => {
    try {
      await program.methods
        .initStakePool()
        .accounts(initAccounts(wrongDecimalsMint, payer.publicKey, payer.publicKey))
        .rpc();
      assert.fail("Expected ConstraintMintDecimals");
    } catch (err: any) {
      const detail = [err?.error?.errorCode?.code, err?.message, ...(err?.logs ?? [])].join("\n");
      assert.include(detail, "ConstraintMintDecimals");
    }
    const info = await connection.getAccountInfo(stakePool);
    assert.isNull(info, "a mint with the wrong decimals must not create the singleton");
  });

  it("lets the program upgrade authority initialize the stake pool with a 6-decimal mint", async () => {
    await program.methods
      .initStakePool()
      .accounts(initAccounts(usdcMint, poolAuthority.publicKey, payer.publicKey))
      .signers([poolAuthority])
      .rpc();

    const pool = await program.account.stakePool.fetch(stakePool);
    assert.equal(pool.authority.toBase58(), poolAuthority.publicKey.toBase58());
    assert.equal(pool.usdcMint.toBase58(), usdcMint.toBase58());
    assert.equal(pool.yieldRateBpsAnnual, 300);
    assert.equal(pool.totalStaked.toNumber(), 0);
  });
});
