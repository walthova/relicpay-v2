import * as anchor from "@coral-xyz/anchor";
import { createAccount, createMint, getAccount, mintTo } from "@solana/spl-token";
import { assert } from "chai";
import { rejects } from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import {
  Connection,
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  SystemProgram,
  Transaction,
} from "@solana/web3.js";

const idl: anchor.Idl = require("../target/idl/relicpay.json");
const usdc = (n: number) => new anchor.BN(n * 1_000_000);
const programId = new PublicKey(idl.address);
const programData = PublicKey.findProgramAddressSync(
  [programId.toBuffer()],
  new PublicKey("BPFLoaderUpgradeab1e11111111111111111111111"),
)[0];
const pda = (seed: string, ...keys: Buffer[]) =>
  PublicKey.findProgramAddressSync([Buffer.from(seed), ...keys], programId)[0];

const stakePool = pda("stake_pool");
const poolVault = pda("pool_vault", stakePool.toBuffer());
const creditConfig = pda("credit_config");
const lendingPool = pda("lending_pool");
const lendingVault = pda("lending_vault", lendingPool.toBuffer());
const interval = 3600;

const wsReady = () =>
  new Promise<boolean>((done) => {
    const socket = connect(29900, "127.0.0.1");
    socket.once("error", () => done(false));
    socket.once("connect", () => {
      socket.end();
      done(true);
    });
  });

async function startValidator(root: string, payer: Keypair) {
  const connection = new Connection("http://127.0.0.1:29899", "confirmed");
  const validator = spawn(
    "solana-test-validator",
    [
      "--ledger",
      join(root, "ledger"),
      "--rpc-port",
      "29899",
      "--faucet-port",
      "29801",
      "--gossip-port",
      "29802",
      "--dynamic-port-range",
      "30200-30250",
      "--mint",
      payer.publicKey.toBase58(),
      "--upgradeable-program",
      programId.toBase58(),
      resolve(__dirname, "../target/deploy/relicpay.so"),
      payer.publicKey.toBase58(),
      "--quiet",
    ],
    { stdio: ["ignore", "pipe", "pipe"] },
  );
  let diagnostics = "";
  for (const stream of [validator.stdout, validator.stderr]) {
    stream.setEncoding("utf8").on("data", (chunk) => {
      diagnostics = (diagnostics + chunk).slice(-4000);
    });
  }
  let stopped = false;
  const closed = new Promise<void>((done) =>
    validator.once("close", () => {
      stopped = true;
      done();
    }),
  );
  validator.on("error", (error) => {
    diagnostics += error.message;
  });
  const stop = async () => {
    if (!stopped) {
      await delay(600);
      validator.kill("SIGTERM");
    }
    await closed;
  };
  try {
    const readyBy = Date.now() + 20_000;
    while (true) {
      const loaded = await connection
        .getMultipleAccountsInfo([payer.publicKey, programId])
        .catch(() => null);
      if (loaded?.[0] && loaded[1]?.executable && (await connection.getSlot()) > 1 && (await wsReady())) {
        break;
      }
      if (stopped || Date.now() > readyBy) {
        throw new Error(`Guard validator did not start: ${diagnostics}`);
      }
      await delay(200);
    }
    const provider = new anchor.AnchorProvider(connection, new anchor.Wallet(payer), {
      commitment: "confirmed",
      preflightCommitment: "confirmed",
    });
    return { connection, provider, program: new anchor.Program<any>(idl, provider), stop };
  } catch (error) {
    await stop();
    throw error;
  }
}

async function expectError(run: () => Promise<unknown>, code: string) {
  await rejects(run, (error: any) => {
    const detail = [error?.error?.errorCode?.code, error?.message, ...(error?.logs ?? [])].join("\n");
    assert.include(detail, code, detail);
    return true;
  });
}

describe("lending-pool security guards and authority rotation", () => {
  const payer = Keypair.generate();
  const agent = Keypair.generate();
  const merchant = Keypair.generate();
  let root: string;
  let local: Awaited<ReturnType<typeof startValidator>>;
  let usdcMint: PublicKey;
  let providerUsdc: PublicKey;
  let merchantUsdc: PublicKey;

  const balance = async (address: PublicKey) => (await getAccount(local.connection, address)).amount;
  const fetchConfig = () => local.program.account.creditConfig.fetch(creditConfig) as Promise<any>;
  const fetchPool = () => local.program.account.lendingPool.fetch(lendingPool) as Promise<any>;
  const fetchLine = (creditLine: PublicKey) =>
    local.program.account.creditLine.fetch(creditLine) as Promise<any>;
  const fetchDraw = (creditDraw: PublicKey) =>
    local.program.account.creditDraw.fetch(creditDraw) as Promise<any>;

  async function fundSol(recipient: PublicKey) {
    await local.provider.sendAndConfirm(
      new Transaction().add(
        SystemProgram.transfer({
          fromPubkey: payer.publicKey,
          toPubkey: recipient,
          lamports: LAMPORTS_PER_SOL,
        }),
      ),
    );
  }

  async function createBorrower(stakeAmount: number) {
    const owner = Keypair.generate();
    await fundSol(owner.publicKey);
    const ownerUsdc = await createAccount(local.connection, payer, usdcMint, owner.publicKey);
    await mintTo(local.connection, payer, usdcMint, ownerUsdc, payer, (stakeAmount + 1_000) * 1_000_000);
    const userStake = pda("user_stake", owner.publicKey.toBuffer());
    const creditLine = pda("credit_line", owner.publicKey.toBuffer());
    const mandate = pda("agent_mandate", owner.publicKey.toBuffer(), agent.publicKey.toBuffer());
    await local.program.methods
      .stakeUsdc(usdc(stakeAmount))
      .accounts({ stakePool, poolVault, userStake, user: owner.publicKey, userUsdc: ownerUsdc })
      .signers([owner])
      .rpc();
    await local.program.methods
      .createAgentMandate({
        perPurchaseCap: usdc(2_000),
        periodCap: usdc(4_000),
        periodSeconds: new anchor.BN(86400),
        maxPurchasesPerPeriod: 20,
        approvalThreshold: usdc(0),
        expiresAt: new anchor.BN(0),
        delegatedAllowance: usdc(50),
        allowedMerchants: [merchant.publicKey],
      })
      .accounts({ mandate, owner: owner.publicKey, agent: agent.publicKey, ownerUsdc })
      .signers([owner])
      .rpc();
    const generation = (
      (await local.program.account.mandateGeneration.fetch(
        pda("mandate_generation", mandate.toBuffer()),
      )) as any
    ).generation as anchor.BN;
    await local.program.methods
      .authorizeAgentCredit(generation)
      .accountsPartial({ owner: owner.publicKey, mandate })
      .signers([owner])
      .rpc();
    return {
      owner,
      ownerUsdc,
      userStake,
      creditLine,
      mandate,
      drawAddress: (product: string) => pda("credit_draw", owner.publicKey.toBuffer(), Buffer.from(product)),
    };
  }

  function drawIx(
    borrower: Awaited<ReturnType<typeof createBorrower>>,
    product: string,
    amount: anchor.BN,
  ) {
    return local.program.methods
      .agentDrawCredit(amount, 2, new anchor.BN(interval), product)
      .accountsPartial({
        lendingPool,
        lendingVault,
        creditConfig,
        stakePool,
        owner: borrower.owner.publicKey,
        userStake: borrower.userStake,
        creditLine: borrower.creditLine,
        mandate: borrower.mandate,
        creditDraw: borrower.drawAddress(product),
        agent: agent.publicKey,
        merchant: merchant.publicKey,
        merchantUsdc,
      })
      .instruction();
  }

  function repayIx(
    borrower: Awaited<ReturnType<typeof createBorrower>>,
    product: string,
    amount: anchor.BN,
  ) {
    return local.program.methods
      .repayCreditDraw(amount)
      .accountsPartial({
        lendingPool,
        lendingVault,
        owner: borrower.owner.publicKey,
        ownerUsdc: borrower.ownerUsdc,
        creditLine: borrower.creditLine,
        creditDraw: borrower.drawAddress(product),
      })
      .instruction();
  }

  function unstakeIx(borrower: Awaited<ReturnType<typeof createBorrower>>, amount: anchor.BN) {
    return local.program.methods
      .unstakeUsdc(amount)
      .accounts({
        stakePool,
        poolVault,
        user: borrower.owner.publicKey,
        userStake: borrower.userStake,
        userUsdc: borrower.ownerUsdc,
      })
      .instruction();
  }

  before(async () => {
    root = await mkdtemp(join(tmpdir(), "relicpay-guards-"));
    local = await startValidator(root, payer);
    await fundSol(agent.publicKey);
    usdcMint = await createMint(local.connection, payer, payer.publicKey, null, 6);
    providerUsdc = await createAccount(local.connection, payer, usdcMint, payer.publicKey);
    merchantUsdc = await createAccount(local.connection, payer, usdcMint, merchant.publicKey);
    await mintTo(local.connection, payer, usdcMint, providerUsdc, payer, 5_000_000_000);
    await local.program.methods
      .initStakePool()
      .accounts({
        stakePool, poolVault, usdcMint, authority: payer.publicKey,
        upgradeAuthority: payer.publicKey, programData,
      })
      .rpc();
    await local.program.methods
      .initCreditConfig()
      .accounts({
        creditConfig,
        authority: payer.publicKey,
        upgradeAuthority: payer.publicKey,
        programData,
        stakePool,
        usdcMint,
      })
      .rpc();
    await local.program.methods
      .initLendingPool()
      .accountsPartial({
        lendingPool,
        lendingVault,
        creditConfig,
        authority: payer.publicKey,
        upgradeAuthority: payer.publicKey,
        programData,
        usdcMint,
      })
      .rpc();
    await local.program.methods
      .updateCreditConfig(8000, false)
      .accountsPartial({ creditConfig, authority: payer.publicKey })
      .rpc();
    await local.program.methods
      .fundLendingPool(usdc(1_000))
      .accounts({
        lendingPool,
        lendingVault,
        provider: payer.publicKey,
        providerUsdc,
        lenderPosition: pda("lender_position", lendingPool.toBuffer(), payer.publicKey.toBuffer()),
      })
      .rpc();
  });

  after(async () => {
    try {
      if (local) await local.stop();
    } finally {
      if (root) await rm(root, { recursive: true, force: true });
    }
  });

  it("toggles emergency pause on credit config without changing LTV while allowing repayments", async () => {
    const borrower = await createBorrower(500);
    await local.provider.sendAndConfirm(new Transaction().add(await drawIx(borrower, "p-open", usdc(100))), [agent]);

    await expectError(
      () =>
        local.program.methods
          .setCreditPaused(true)
          .accounts({ creditConfig, authority: agent.publicKey })
          .signers([agent])
          .rpc(),
      "Unauthorized",
    );

    await local.program.methods
      .setCreditPaused(true)
      .accounts({ creditConfig, authority: payer.publicKey })
      .rpc();
    const pausedCfg = await fetchConfig();
    assert.isTrue(pausedCfg.paused);
    assert.equal(pausedCfg.ltvBps, 8000);

    await expectError(
      async () =>
        local.provider.sendAndConfirm(
          new Transaction().add(await drawIx(borrower, "p-blocked", usdc(10))),
          [agent],
        ),
      "CreditPaused",
    );

    // Partial and full repayments succeed while credit draws are paused.
    const vaultBefore = await balance(lendingVault);
    await local.provider.sendAndConfirm(
      new Transaction().add(await repayIx(borrower, "p-open", usdc(40))),
      [borrower.owner],
    );
    await local.provider.sendAndConfirm(
      new Transaction().add(await repayIx(borrower, "p-open", usdc(60))),
      [borrower.owner],
    );
    assert.equal(await balance(lendingVault), vaultBefore + 100_000_000n);
    assert.property((await fetchDraw(borrower.drawAddress("p-open"))).state, "repaid");
    assert.equal((await fetchLine(borrower.creditLine)).outstandingDebt.toString(), "0");
    assert.equal((await fetchPool()).activePrincipal.toString(), "0");

    // Closing repaid draw and unstaking collateral still work while paused.
    await local.program.methods
      .closeCreditDraw()
      .accountsPartial({ owner: borrower.owner.publicKey, creditDraw: borrower.drawAddress("p-open") })
      .signers([borrower.owner])
      .rpc();
    await local.provider.sendAndConfirm(new Transaction().add(await unstakeIx(borrower, usdc(100))), [
      borrower.owner,
    ]);

    // Unpausing restores draws immediately.
    await local.program.methods
      .setCreditPaused(false)
      .accounts({ creditConfig, authority: payer.publicKey })
      .rpc();
    assert.isFalse((await fetchConfig()).paused);
    await local.provider.sendAndConfirm(
      new Transaction().add(await drawIx(borrower, "p-resumed", usdc(20))),
      [agent],
    );
    await local.provider.sendAndConfirm(
      new Transaction().add(await repayIx(borrower, "p-resumed", usdc(20))),
      [borrower.owner],
    );
  });

  async function waitForSlot(targetSlot: number) {
    while ((await local.connection.getSlot(local.provider.opts.preflightCommitment)) < targetSlot) {
      await delay(150);
    }
  }

  it("blocks same-slot multi-draw, draw-and-repay, and draw-and-unstake flash-loan bundles", async () => {
    const borrower = await createBorrower(500);
    await local.program.methods
      .updateLendingPoolGuards(new anchor.BN(0), 0, new anchor.BN(1))
      .accounts({ lendingPool, authority: payer.publicKey })
      .rpc();

    try {
      // Two draws for the same credit line in one transaction share a slot and must fail.
      await expectError(
        async () =>
          local.provider.sendAndConfirm(
            new Transaction().add(
              await drawIx(borrower, "flash-a", usdc(25)),
              await drawIx(borrower, "flash-b", usdc(25)),
            ),
            [agent],
          ),
        "SameSlotCreditActivity",
      );

      // Atomic draw + repay in the same transaction (flash-loan round trip) must fail.
      await expectError(
        async () =>
          local.provider.sendAndConfirm(
            new Transaction().add(
              await drawIx(borrower, "flash-rt", usdc(50)),
              await repayIx(borrower, "flash-rt", usdc(50)),
            ),
            [agent, borrower.owner],
          ),
        "SameSlotCreditActivity",
      );

      // Atomic draw + collateral unstake in the same transaction must fail.
      await expectError(
        async () =>
          local.provider.sendAndConfirm(
            new Transaction().add(
              await drawIx(borrower, "flash-unstake", usdc(50)),
              await unstakeIx(borrower, usdc(10)),
            ),
            [agent, borrower.owner],
          ),
        "SameSlotCreditActivity",
      );

      // Cleanly executing draw, repay, and unstake across separate slots succeeds.
      await local.provider.sendAndConfirm(
        new Transaction().add(await drawIx(borrower, "flash-clean", usdc(50))),
        [agent],
      );
      const drawState = await fetchDraw(borrower.drawAddress("flash-clean"));
      assert.isAbove(drawState.createdSlot.toNumber(), 0);
      await waitForSlot(drawState.createdSlot.toNumber() + 1);
      await local.provider.sendAndConfirm(
        new Transaction().add(await repayIx(borrower, "flash-clean", usdc(50))),
        [borrower.owner],
      );
      await local.provider.sendAndConfirm(new Transaction().add(await unstakeIx(borrower, usdc(10))), [
        borrower.owner,
      ]);
    } finally {
      await local.program.methods
        .updateLendingPoolGuards(new anchor.BN(0), 0, new anchor.BN(0))
        .accounts({ lendingPool, authority: payer.publicKey })
        .rpc();
    }
  });

  it("enforces per-draw cap, utilization cap, and multi-slot draw cooldown on the lending pool", async () => {
    const borrower = await createBorrower(1_000);

    await expectError(
      () =>
        local.program.methods
          .updateLendingPoolGuards(usdc(400), 5000, new anchor.BN(0))
          .accounts({ lendingPool, authority: agent.publicKey })
          .signers([agent])
          .rpc(),
      "Unauthorized",
    );
    await expectError(
      () =>
        local.program.methods
          .updateLendingPoolGuards(usdc(400), 10001, new anchor.BN(0))
          .accounts({ lendingPool, authority: payer.publicKey })
          .rpc(),
      "InvalidUtilizationCap",
    );

    // Pool has 1,000 USDC liquidity: cap each draw at 400 USDC and utilization at 50% (500 USDC).
    await local.program.methods
      .updateLendingPoolGuards(usdc(400), 5000, new anchor.BN(0))
      .accounts({ lendingPool, authority: payer.publicKey })
      .rpc();

    try {
      await expectError(
        async () =>
          local.provider.sendAndConfirm(
            new Transaction().add(await drawIx(borrower, "over-draw-cap", usdc(400).addn(1))),
            [agent],
          ),
        "DrawCapExceeded",
      );

      await local.provider.sendAndConfirm(
        new Transaction().add(await drawIx(borrower, "cap-1", usdc(400))),
        [agent],
      );
      assert.equal((await fetchPool()).activePrincipal.toString(), "400000000");

      // Next draw of 100 USDC + 1 base unit exceeds 50% utilization on 1,000 USDC total assets.
      await expectError(
        async () =>
          local.provider.sendAndConfirm(
            new Transaction().add(await drawIx(borrower, "over-util", usdc(100).addn(1))),
            [agent],
          ),
        "UtilizationCapExceeded",
      );

      // Exact 100 USDC hits 50.00% utilization and succeeds.
      await local.provider.sendAndConfirm(
        new Transaction().add(await drawIx(borrower, "cap-2", usdc(100))),
        [agent],
      );
      assert.equal((await fetchPool()).activePrincipal.toString(), "500000000");

      // Repaying 100 USDC restores 100 USDC of utilization headroom.
      await local.provider.sendAndConfirm(
        new Transaction().add(await repayIx(borrower, "cap-2", usdc(100))),
        [borrower.owner],
      );
      assert.equal((await fetchPool()).activePrincipal.toString(), "400000000");

      // Set a 5-slot cooldown between draws on the same credit line.
      await local.program.methods
        .updateLendingPoolGuards(usdc(400), 5000, new anchor.BN(5))
        .accounts({ lendingPool, authority: payer.publicKey })
        .rpc();

      const priorSlot = (await fetchLine(borrower.creditLine)).lastDrawSlot.toNumber();
      await waitForSlot(priorSlot + 5);
      await local.provider.sendAndConfirm(
        new Transaction().add(await drawIx(borrower, "cool-1", usdc(50))),
        [agent],
      );
      const lastSlot = (await fetchLine(borrower.creditLine)).lastDrawSlot.toNumber();
      await expectError(
        async () =>
          local.provider.sendAndConfirm(
            new Transaction().add(await drawIx(borrower, "cool-early", usdc(10))),
            [agent],
          ),
        "SameSlotCreditActivity",
      );

      await waitForSlot(lastSlot + 5);
      await local.provider.sendAndConfirm(
        new Transaction().add(await drawIx(borrower, "cool-ok", usdc(50))),
        [agent],
      );
      const coolOkSlot = (await fetchDraw(borrower.drawAddress("cool-ok"))).createdSlot.toNumber();
      await waitForSlot(coolOkSlot + 1);

      // Clean up active draws so pool liquidity returns to 1,000 USDC.
      await local.provider.sendAndConfirm(
        new Transaction().add(await repayIx(borrower, "cap-1", usdc(400))),
        [borrower.owner],
      );
      await local.provider.sendAndConfirm(
        new Transaction().add(await repayIx(borrower, "cool-1", usdc(50))),
        [borrower.owner],
      );
      await local.provider.sendAndConfirm(
        new Transaction().add(await repayIx(borrower, "cool-ok", usdc(50))),
        [borrower.owner],
      );
    } finally {
      await local.program.methods
        .updateLendingPoolGuards(new anchor.BN(0), 0, new anchor.BN(0))
        .accounts({ lendingPool, authority: payer.publicKey })
        .rpc();
    }
  });

  it("restricts the pause guardian and preserves pause state across guardian rotation", async () => {
    const guardian = Keypair.generate();
    const successor = Keypair.generate();
    const pauseAs = (signer: Keypair, paused: boolean) =>
      local.program.methods.setCreditPaused(paused)
        .accounts({ creditConfig, authority: signer.publicKey })
        .signers(signer === payer ? [] : [signer]).rpc();
    const proposeAs = (signer: Keypair, candidate: PublicKey | null) =>
      local.program.methods.proposeCreditGuardian(candidate)
        .accounts({ creditConfig, authority: signer.publicKey })
        .signers(signer === payer ? [] : [signer]).rpc();
    const acceptAs = (signer: Keypair) =>
      local.program.methods.acceptCreditGuardian()
        .accounts({ creditConfig, newGuardian: signer.publicKey })
        .signers(signer === payer ? [] : [signer]).rpc();

    const initial = await fetchConfig();
    assert.equal(initial.guardian.toBase58(), payer.publicKey.toBase58());
    assert.isNull(initial.pendingGuardian);
    assert.equal(initial.guardianEpoch.toString(), "0");
    assert.isFalse(initial.paused);
    await expectError(() => proposeAs(payer, PublicKey.default), "InvalidGuardianRotation");
    await expectError(() => proposeAs(payer, payer.publicKey), "InvalidGuardianRotation");
    await proposeAs(payer, guardian.publicKey);
    assert.equal((await fetchConfig()).pendingGuardian.toBase58(), guardian.publicKey.toBase58());
    await expectError(() => pauseAs(guardian, true), "Unauthorized");
    await expectError(() => acceptAs(successor), "Unauthorized");
    await proposeAs(payer, null);
    await expectError(() => acceptAs(guardian), "Unauthorized");
    await proposeAs(payer, guardian.publicKey);
    await acceptAs(guardian);
    assert.isFalse((await fetchConfig()).paused);

    await pauseAs(guardian, true);
    assert.isTrue((await fetchConfig()).paused);
    await expectError(() => pauseAs(guardian, false), "GuardianCannotUnpause");
    await expectError(() => proposeAs(guardian, successor.publicKey), "Unauthorized");
    await expectError(
      () => local.program.methods.updateCreditConfig(0, false)
        .accounts({ creditConfig, authority: guardian.publicKey }).signers([guardian]).rpc(),
      "ConstraintHasOne",
    );
    await expectError(
      () => local.program.methods.updateLendingPoolGuards(usdc(1), 1, new anchor.BN(1))
        .accounts({ lendingPool, authority: guardian.publicKey }).signers([guardian]).rpc(),
      "Unauthorized",
    );

    await proposeAs(payer, successor.publicKey);
    assert.isTrue((await fetchConfig()).paused);
    await acceptAs(successor);
    const rotated = await fetchConfig();
    assert.isTrue(rotated.paused);
    assert.equal(rotated.guardian.toBase58(), successor.publicKey.toBase58());
    assert.equal(rotated.guardianEpoch.toString(), "2");
    assert.equal(rotated.ltvBps, initial.ltvBps);
    assert.isNull(rotated.pendingGuardian);
    await expectError(() => pauseAs(guardian, true), "Unauthorized");
    await expectError(() => pauseAs(successor, false), "GuardianCannotUnpause");
    await pauseAs(payer, false);
    await pauseAs(successor, true);
    assert.isTrue((await fetchConfig()).paused);

    await pauseAs(payer, false);
    await proposeAs(payer, payer.publicKey);
    await acceptAs(payer);
  });

  it("rotates CreditConfig authority via two-step propose and accept and locks out the old key", async () => {
    const nextAuthority = Keypair.generate();
    const pqSuccessor = Keypair.generate();
    const outsider = Keypair.generate();

    await expectError(
      () =>
        local.program.methods
          .proposeCreditAuthority(nextAuthority.publicKey)
          .accounts({ creditConfig, authority: outsider.publicKey })
          .signers([outsider])
          .rpc(),
      "Unauthorized",
    );
    await expectError(
      () =>
        local.program.methods
          .proposeCreditAuthority(payer.publicKey)
          .accounts({ creditConfig, authority: payer.publicKey })
          .rpc(),
      "InvalidAuthorityRotation",
    );
    await expectError(
      () =>
        local.program.methods
          .proposeCreditAuthority(PublicKey.default)
          .accounts({ creditConfig, authority: payer.publicKey })
          .rpc(),
      "InvalidAuthorityRotation",
    );

    // Propose and cancel before re-proposing.
    await local.program.methods
      .proposeCreditAuthority(nextAuthority.publicKey)
      .accounts({ creditConfig, authority: payer.publicKey })
      .rpc();
    assert.equal((await fetchConfig()).pendingAuthority.toBase58(), nextAuthority.publicKey.toBase58());

    // Pending authority has no privileges before accepting.
    await expectError(
      () =>
        local.program.methods
          .setCreditPaused(true)
          .accounts({ creditConfig, authority: nextAuthority.publicKey })
          .signers([nextAuthority])
          .rpc(),
      "Unauthorized",
    );

    await local.program.methods
      .proposeCreditAuthority(null)
      .accounts({ creditConfig, authority: payer.publicKey })
      .rpc();
    assert.isNull((await fetchConfig()).pendingAuthority);
    await expectError(
      () =>
        local.program.methods
          .acceptCreditAuthority()
          .accounts({ creditConfig, newAuthority: nextAuthority.publicKey })
          .signers([nextAuthority])
          .rpc(),
      "Unauthorized",
    );

    // Re-propose, reject outsider accept, then accept with nextAuthority.
    await local.program.methods
      .proposeCreditAuthority(nextAuthority.publicKey)
      .accounts({ creditConfig, authority: payer.publicKey })
      .rpc();
    await expectError(
      () =>
        local.program.methods
          .acceptCreditAuthority()
          .accounts({ creditConfig, newAuthority: outsider.publicKey })
          .signers([outsider])
          .rpc(),
      "Unauthorized",
    );
    await local.program.methods
      .acceptCreditAuthority()
      .accounts({ creditConfig, newAuthority: nextAuthority.publicKey })
      .signers([nextAuthority])
      .rpc();

    const rotated = await fetchConfig();
    assert.equal(rotated.authority.toBase58(), nextAuthority.publicKey.toBase58());
    assert.isNull(rotated.pendingAuthority);
    assert.equal(rotated.authorityEpoch.toString(), "1");

    // Old authority is immediately locked out.
    await expectError(
      () =>
        local.program.methods
          .setCreditPaused(true)
          .accounts({ creditConfig, authority: payer.publicKey })
          .rpc(),
      "Unauthorized",
    );

    // The new authority can operate and repeat signing-key rotation.
    await local.program.methods
      .setCreditPaused(true)
      .accounts({ creditConfig, authority: nextAuthority.publicKey })
      .signers([nextAuthority])
      .rpc();
    await local.program.methods
      .setCreditPaused(false)
      .accounts({ creditConfig, authority: nextAuthority.publicKey })
      .signers([nextAuthority])
      .rpc();
    await local.program.methods
      .proposeCreditAuthority(pqSuccessor.publicKey)
      .accounts({ creditConfig, authority: nextAuthority.publicKey })
      .signers([nextAuthority])
      .rpc();
    await local.program.methods
      .acceptCreditAuthority()
      .accounts({ creditConfig, newAuthority: pqSuccessor.publicKey })
      .signers([pqSuccessor])
      .rpc();
    assert.equal((await fetchConfig()).authorityEpoch.toString(), "2");
    assert.equal((await fetchConfig()).authority.toBase58(), pqSuccessor.publicKey.toBase58());
  });

  it("rotates LendingPool authority via two-step propose and accept and locks out the old key", async () => {
    const nextPoolAuthority = Keypair.generate();
    const outsider = Keypair.generate();

    await expectError(
      () =>
        local.program.methods
          .proposeLendingPoolAuthority(nextPoolAuthority.publicKey)
          .accounts({ lendingPool, authority: outsider.publicKey })
          .signers([outsider])
          .rpc(),
      "Unauthorized",
    );
    await expectError(
      () =>
        local.program.methods
          .proposeLendingPoolAuthority(payer.publicKey)
          .accounts({ lendingPool, authority: payer.publicKey })
          .rpc(),
      "InvalidAuthorityRotation",
    );
    await expectError(
      () =>
        local.program.methods
          .proposeLendingPoolAuthority(PublicKey.default)
          .accounts({ lendingPool, authority: payer.publicKey })
          .rpc(),
      "InvalidAuthorityRotation",
    );

    await local.program.methods
      .proposeLendingPoolAuthority(nextPoolAuthority.publicKey)
      .accounts({ lendingPool, authority: payer.publicKey })
      .rpc();
    assert.equal(
      (await fetchPool()).pendingAuthority.toBase58(),
      nextPoolAuthority.publicKey.toBase58(),
    );

    await expectError(
      () =>
        local.program.methods
          .acceptLendingPoolAuthority()
          .accounts({ lendingPool, newAuthority: outsider.publicKey })
          .signers([outsider])
          .rpc(),
      "Unauthorized",
    );

    await local.program.methods
      .acceptLendingPoolAuthority()
      .accounts({ lendingPool, newAuthority: nextPoolAuthority.publicKey })
      .signers([nextPoolAuthority])
      .rpc();

    const rotated = await fetchPool();
    assert.equal(rotated.authority.toBase58(), nextPoolAuthority.publicKey.toBase58());
    assert.isNull(rotated.pendingAuthority);
    assert.equal(rotated.authorityEpoch.toString(), "1");

    // Old authority is immediately locked out; new authority can update guards.
    await expectError(
      () =>
        local.program.methods
          .updateLendingPoolGuards(usdc(200), 8000, new anchor.BN(1))
          .accounts({ lendingPool, authority: payer.publicKey })
          .rpc(),
      "Unauthorized",
    );
    await local.program.methods
      .updateLendingPoolGuards(usdc(200), 8000, new anchor.BN(1))
      .accounts({ lendingPool, authority: nextPoolAuthority.publicKey })
      .signers([nextPoolAuthority])
      .rpc();
    const updated = await fetchPool();
    assert.equal(updated.maxDrawAmount.toString(), "200000000");
    assert.equal(updated.maxUtilizationBps, 8000);
    assert.equal(updated.minDrawSlotGap.toString(), "1");
  });
});
