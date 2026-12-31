import * as anchor from "@coral-xyz/anchor";
import { AccountLayout, createAccount, createMint, createMintToInstruction, getAccount, MintLayout, mintTo } from "@solana/spl-token";
import { Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, SYSVAR_CLOCK_PUBKEY, SystemProgram, Transaction } from "@solana/web3.js";
import { assert } from "chai";
import { rejects } from "node:assert/strict";
import { spawn } from "node:child_process";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { connect } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const idl: anchor.Idl = require("../target/idl/relicpay.json");
const mockIdl: anchor.Idl = require("../target/idl/mock_kamino_lend.json");
const programId = new PublicKey(idl.address);
const mockKaminoProgram = new PublicKey(mockIdl.address);
const pda = (seed: string, ...keys: Buffer[]) =>
  PublicKey.findProgramAddressSync([Buffer.from(seed), ...keys], programId)[0];
const programData = PublicKey.findProgramAddressSync(
  [programId.toBuffer()], new PublicKey("BPFLoaderUpgradeab1e11111111111111111111111"),
)[0];
const stakePool = pda("stake_pool");
const poolVault = pda("pool_vault", stakePool.toBuffer());
const lendingPool = pda("lending_pool");
const lendingVault = pda("lending_vault", lendingPool.toBuffer());
const creditConfig = pda("credit_config");
const collateralStrategy = pda("collateral_strategy");
const strategyCollateralVault = pda("strategy_collateral_vault", collateralStrategy.toBuffer());
const bn = (n: number) => new anchor.BN(n);
const u64 = (n: anchor.BN) => BigInt(n.toString());
const wsReady = () => new Promise<boolean>((done) => {
  const socket = connect(29800, "127.0.0.1");
  socket.once("error", () => done(false));
  socket.once("connect", () => { socket.end(); done(true); });
});

async function expectError(run: () => Promise<unknown>, code: string) {
  await rejects(run, (error: any) => {
    const detail = [error?.error?.errorCode?.code, error?.message, ...(error?.logs ?? [])].join("\n");
    assert.include(detail, code, detail);
    return true;
  });
}

describe("mock-backed collateral deployment", () => {
  const payer = Keypair.generate();
  const allocator = Keypair.generate();
  const nextAllocator = Keypair.generate();
  const guardian = Keypair.generate();
  const lender = Keypair.generate();
  const agent = Keypair.generate();
  const merchant = Keypair.generate();
  const owner = Keypair.generate();
  const other = Keypair.generate();
  const userStake = pda("user_stake", owner.publicKey.toBuffer());
  const otherStake = pda("user_stake", other.publicKey.toBuffer());
  const creditLine = pda("credit_line", owner.publicKey.toBuffer());
  const mandate = pda("agent_mandate", owner.publicKey.toBuffer(), agent.publicKey.toBuffer());
  const drawAddress = (product: string) => pda("credit_draw", owner.publicKey.toBuffer(), Buffer.from(product));
  let root: string;
  let stop: (() => Promise<void>) | undefined;
  let connection: Connection;
  let provider: anchor.AnchorProvider;
  let program: anchor.Program<any>;
  let mock: anchor.Program<any>;
  let usdcMint: PublicKey;
  let providerUsdc: PublicKey;
  let ownerUsdc: PublicKey;
  let otherUsdc: PublicKey;
  let merchantUsdc: PublicKey;
  let approvedReserve: PublicKey;
  let reserveCollateralMint: PublicKey;
  let reserveLiquiditySupply: PublicKey;

  async function startValidator(ledger: string, fixtures?: string) {
    connection = new Connection("http://127.0.0.1:29799", "confirmed");
    const validator = spawn("solana-test-validator", [
      "--ledger", ledger, "--rpc-port", "29799", "--faucet-port", "29701", "--gossip-port", "29702",
      "--dynamic-port-range", "30300-30350", "--mint", payer.publicKey.toBase58(),
      ...[["relicpay", programId], ["mock_kamino_lend", mockKaminoProgram]].flatMap(([name, id]) => [
        "--upgradeable-program", id.toString(), resolve(__dirname, "../target/deploy", name + ".so"),
        payer.publicKey.toBase58(),
      ]),
      ...(fixtures ? ["--account-dir", fixtures] : []), "--quiet",
    ], { stdio: ["ignore", "pipe", "pipe"] });
    let diagnostics = "";
    let stopped = false;
    const closed = new Promise<void>((done) => validator.once("close", () => { stopped = true; done(); }));
    for (const stream of [validator.stdout, validator.stderr]) {
      stream.setEncoding("utf8").on("data", (chunk) => { diagnostics = (diagnostics + chunk).slice(-4000); });
    }
    validator.on("error", (error) => { diagnostics += error.message; });
    stop = async () => {
      if (!stopped) {
        await delay(600);
        validator.kill("SIGTERM");
      }
      await closed;
    };
    const readyBy = Date.now() + 20_000;
    while (true) {
      const loaded = await connection.getMultipleAccountsInfo([payer.publicKey, programId, mockKaminoProgram])
        .catch(() => null);
      if (loaded?.[0] && loaded[1]?.executable && loaded[2]?.executable && await connection.getSlot() > 1 && await wsReady()) break;
      if (stopped || Date.now() > readyBy) throw new Error(`Strategy validator did not start: ${diagnostics}`);
      await delay(200);
    }
    provider = new anchor.AnchorProvider(connection, new anchor.Wallet(payer), {
      commitment: "confirmed", preflightCommitment: "confirmed",
    });
    program = new anchor.Program<any>(idl, provider);
    mock = new anchor.Program<any>(mockIdl, provider);
  }

  const position = () => ({
    collateralStrategy, stakePool, poolVault, strategyCollateralVault, approvedReserve,
    reserveLiquiditySupply, reserveCollateralMint, mockKaminoProgram,
  });
  const init = (key: PublicKey) => program.methods.initCollateralStrategy(key, 7000, bn(20))
    .accountsPartial({
      authority: payer.publicKey, creditConfig, lendingPool, stakePool, collateralStrategy,
      strategyCollateralVault, approvedReserve, reserveCollateralMint, reserveLiquiditySupply,
    }).rpc();
  const deploy = (amount: number, signer = allocator, reserve = approvedReserve) =>
    program.methods.deployCollateral(bn(amount)).accountsPartial({
      position: { ...position(), approvedReserve: reserve }, creditConfig, lendingPool, allocator: signer.publicKey,
    }).signers([signer]).rpc();
  const recall = (amount: number, signer = allocator) => program.methods.recallCollateral(bn(amount))
    .accountsPartial({ position: position(), caller: signer.publicKey, creditConfig })
    .signers(signer === payer ? [] : [signer]).rpc();
  const limits = (cap: number, paused: boolean) => program.methods.updateStrategyLimits(cap, bn(20), paused)
    .accountsPartial({ collateralStrategy, authority: payer.publicKey }).rpc();
  const creditPause = (paused: boolean) => program.methods.setCreditPaused(paused)
    .accountsPartial({ creditConfig, authority: payer.publicKey }).rpc();
  const redemptionAdjustment = (adjustment: number) => mock.methods.setRedemptionAdjustment(bn(adjustment))
    .accountsPartial({ reserve: approvedReserve, authority: payer.publicKey }).rpc();
  const draw = (product: string, amount: number, includeStrategy = true) =>
    program.methods.agentDrawCredit(bn(amount), 2, bn(1), product)
      .accountsPartial({
        creditConfig, lendingPool, lendingVault, stakePool, poolVault, userStake, creditLine, mandate,
        owner: owner.publicKey, agent: agent.publicKey, merchant: merchant.publicKey, merchantUsdc,
        creditDraw: drawAddress(product), ...(includeStrategy ? {} : { collateralStrategy: programId }),
      }).signers([agent]).rpc();
  const unstakeOther = (amount: number) => program.methods.unstakeUsdc(bn(amount))
    .accountsPartial({ user: other.publicKey, userUsdc: otherUsdc, userStake: otherStake })
    .signers([other]).rpc();
  const acknowledge = (topUp?: Transaction) => program.methods.acknowledgeStrategyLoss()
    .accountsPartial({ collateralStrategy, authority: payer.publicKey, stakePool, poolVault })
    .preInstructions(topUp?.instructions ?? []).rpc();
  const fetchStrategy = () => program.account.collateralStrategy.fetch(collateralStrategy) as Promise<any>;
  const fetchPool = () => program.account.stakePool.fetch(stakePool) as Promise<any>;
  const fetchStake = (address: PublicKey) => program.account.userStake.fetch(address) as Promise<any>;
  const balance = async (address: PublicKey) => (await getAccount(connection, address)).amount;

  async function assertConservation(deployed: bigint, loss: bigint, surplus: bigint) {
    const strategy = await fetchStrategy();
    assert.equal(u64(strategy.deployedPrincipal), deployed);
    assert.equal(u64(strategy.unacknowledgedLoss), loss);
    assert.equal(await balance(strategyCollateralVault), deployed);
    assert.equal(await balance(poolVault) + deployed + loss, u64((await fetchPool()).totalStaked) + surplus);
  }

  before(async () => {
    root = await mkdtemp(join(tmpdir(), "relicpay-strategy-"));
    await startValidator(join(root, "ledger"));
    await provider.sendAndConfirm(new Transaction().add(...[agent, owner, other, guardian, lender, allocator, nextAllocator].map(
      (key) => SystemProgram.transfer({
        fromPubkey: payer.publicKey, toPubkey: key.publicKey, lamports: LAMPORTS_PER_SOL,
      }),
    )));
    usdcMint = await createMint(connection, payer, payer.publicKey, null, 6);
    providerUsdc = await createAccount(connection, payer, usdcMint, payer.publicKey);
    ownerUsdc = await createAccount(connection, payer, usdcMint, owner.publicKey);
    otherUsdc = await createAccount(connection, payer, usdcMint, other.publicKey);
    merchantUsdc = await createAccount(connection, payer, usdcMint, merchant.publicKey);
    await mintTo(connection, payer, usdcMint, ownerUsdc, payer, 100n);
    await mintTo(connection, payer, usdcMint, otherUsdc, payer, 100n);
    await mintTo(connection, payer, usdcMint, providerUsdc, payer, 1_000n);
    await program.methods.initStakePool().accountsPartial({
      stakePool, poolVault, usdcMint, authority: payer.publicKey,
      upgradeAuthority: payer.publicKey, programData,
    }).rpc();
    for (const [staker, userUsdc] of [[owner, ownerUsdc], [other, otherUsdc]] as const) {
      await program.methods.stakeUsdc(bn(100)).accountsPartial({ user: staker.publicKey, userUsdc })
        .signers([staker]).rpc();
    }
    const governance = { upgradeAuthority: payer.publicKey, programData, usdcMint };
    await program.methods.initCreditConfig().accountsPartial({
      ...governance, authority: payer.publicKey, creditConfig, stakePool,
    }).rpc();
    await program.methods.initLendingPool().accountsPartial({
      ...governance, authority: lender.publicKey, creditConfig, lendingPool, lendingVault,
    }).signers([lender]).rpc();
    await program.methods.updateCreditConfig(8000, false).accountsPartial({ authority: payer.publicKey }).rpc();
    await program.methods.proposeCreditGuardian(guardian.publicKey).accountsPartial({ authority: payer.publicKey }).rpc();
    await program.methods.acceptCreditGuardian().accountsPartial({ newGuardian: guardian.publicKey }).signers([guardian]).rpc();
    await program.methods.fundLendingPool(bn(1_000)).accountsPartial({ provider: payer.publicKey, providerUsdc }).rpc();
    await program.methods.createAgentMandate({
      perPurchaseCap: bn(100), periodCap: bn(200), periodSeconds: bn(86400), maxPurchasesPerPeriod: 20,
      approvalThreshold: bn(0), expiresAt: bn(0), delegatedAllowance: bn(1), allowedMerchants: [merchant.publicKey],
    }).accountsPartial({ owner: owner.publicKey, agent: agent.publicKey, ownerUsdc }).signers([owner]).rpc();
    const generationAccount = pda("mandate_generation", mandate.toBuffer());
    const generation = (await program.account.mandateGeneration.fetch(generationAccount) as any).generation;
    await program.methods.authorizeAgentCredit(generation).accountsPartial({ owner: owner.publicKey, mandate })
      .signers([owner]).rpc();
    approvedReserve = PublicKey.findProgramAddressSync([Buffer.from("reserve"), usdcMint.toBuffer()], mockKaminoProgram)[0];
    reserveCollateralMint = await createMint(connection, payer, approvedReserve, null, 6);
    reserveLiquiditySupply = await createAccount(connection, payer, usdcMint, approvedReserve, Keypair.generate());
    await mock.methods.initializeReserve(false).accountsPartial({
      reserve: approvedReserve, authority: payer.publicKey, liquidityMint: usdcMint,
      collateralMint: reserveCollateralMint, reserveLiquiditySupply,
    }).rpc();
  });

  after(async () => {
    try {
      await stop?.();
    } finally {
      if (root) await rm(root, { recursive: true, force: true });
    }
  });

  it("initializes only with an allocator distinct from the guardian and authorities", async () => {
    for (const key of [guardian, payer, lender]) {
      await expectError(() => init(key.publicKey), "InvalidStrategyAllocator");
    }
    await init(allocator.publicKey);
    assert.equal((await fetchStrategy()).approvedReserve.toBase58(), approvedReserve.toBase58());
    await draw("overdue", 70);
    await assertConservation(0n, 0n, 0n);
  });

  it("restricts custody, enforces the deployment cap and preserves the global floor", async () => {
    await expectError(() => deploy(1, guardian), "Unauthorized");
    await expectError(() => deploy(1, allocator, reserveLiquiditySupply), "ConstraintOwner");
    await expectError(() => deploy(0), "InvalidAmount");
    await expectError(() => deploy(141), "CollateralDeploymentCapExceeded");
    await expectError(() => deploy(111), "CollateralDeployedInsufficientLiquidity");
    await deploy(110);
    assert.equal(await balance(poolVault), 90n);
    assert.equal(await balance(reserveLiquiditySupply), 110n);
    await expectError(() => draw("floor", 1), "CollateralDeployedInsufficientLiquidity");
    await expectError(() => unstakeOther(1), "CollateralDeployedInsufficientLiquidity");
    assert.equal(await balance(otherUsdc), 0n);
    assert.equal(u64((await fetchStake(otherStake)).stakedAmount), 100n);
    await assertConservation(110n, 0n, 0n);
  });

  it("blocks deploys on either pause but lets the allocator and guardian recall", async () => {
    await creditPause(true);
    await expectError(() => deploy(1), "CreditPaused");
    await recall(5);
    await assertConservation(105n, 0n, 0n);
    await limits(7000, true);
    await creditPause(false);
    await expectError(() => deploy(1), "CollateralDeploymentPaused");
    await expectError(() => recall(1, other), "Unauthorized");
    await recall(105, guardian);
    await assertConservation(0n, 0n, 0n);
    await limits(7000, false);
  });

  it("rotates the allocator in two steps and invalidates the old allocator", async () => {
    const accept = (candidate: Keypair) => program.methods.acceptStrategyAllocator()
      .accountsPartial({ collateralStrategy, newAllocator: candidate.publicKey }).signers([candidate]).rpc();
    await expectError(() => accept(nextAllocator), "Unauthorized");
    await program.methods.proposeStrategyAllocator(nextAllocator.publicKey)
      .accountsPartial({ collateralStrategy, authority: payer.publicKey }).rpc();
    await expectError(() => accept(allocator), "Unauthorized");
    await accept(nextAllocator);
    const strategy = await fetchStrategy();
    assert.equal(u64(strategy.allocatorEpoch), 1n);
    assert.isNull(strategy.pendingAllocator);
    await expectError(() => deploy(1), "Unauthorized");
    await deploy(40, nextAllocator);
    await assertConservation(40n, 0n, 0n);
  });

  it("records losses, blocks deploys and draws, and only clears the block after restoration", async () => {
    await redemptionAdjustment(-7);
    await recall(40, guardian);
    await assertConservation(0n, 7n, 0n);
    await expectError(() => deploy(1, nextAllocator), "UnacknowledgedStrategyLoss");
    await expectError(() => draw("loss", 1), "UnacknowledgedStrategyLoss");
    await expectError(() => draw("missing-strategy", 1, false), "ConstraintSeeds");
    await expectError(acknowledge, "StrategyLossNotRestored");
    await acknowledge(new Transaction().add(createMintToInstruction(usdcMint, poolVault, payer.publicKey, 7n)));
    await assertConservation(0n, 0n, 0n);
  });

  it("records excess redemption as rewards without changing stake principal", async () => {
    await deploy(40, nextAllocator);
    await assertConservation(40n, 0n, 0n);
    await mintTo(connection, payer, usdcMint, reserveLiquiditySupply, payer, 1n);
    await redemptionAdjustment(8);
    await recall(40, payer);
    assert.equal(u64((await fetchStrategy()).realizedRewards), 8n);
    assert.equal(u64((await fetchStake(userStake)).stakedAmount), 100n);
    assert.equal(u64((await fetchStake(otherStake)).stakedAmount), 100n);
    await assertConservation(0n, 0n, 8n);
    await redemptionAdjustment(0);
    await limits(10_000, false);
    await deploy(40, nextAllocator);
    await assertConservation(40n, 0n, 8n);
  });

  it("fails an under-liquid default atomically, then settles the full recovery after recall", async () => {
    const creditDraw = drawAddress("overdue");
    const aged = await program.account.creditDraw.fetch(creditDraw) as any;
    const clock = (await connection.getAccountInfo(SYSVAR_CLOCK_PUBKEY))!.data.readBigInt64LE(32);
    const positionState = await fetchStrategy();
    const fixtures = join(root, "under-liquid");
    await mkdir(fixtures);
    const keys = [usdcMint, stakePool, poolVault, lendingPool, lendingVault, creditConfig, collateralStrategy,
      strategyCollateralVault, approvedReserve, reserveCollateralMint, reserveLiquiditySupply,
      creditDraw, creditLine, userStake, otherStake, otherUsdc, guardian.publicKey];
    const accounts = await connection.getMultipleAccountsInfo(keys);
    // Replay an overdue draw and a pre-existing position below the floor.
    // Move liquid units to reserve assets without changing total backing.
    const shifted = 108n;
    for (const [i, address] of keys.entries()) {
      const account = accounts[i]!;
      const data = Buffer.from(account.data);
      const updateTokenBalance = (delta: bigint, offset: number) => {
        data.writeBigUInt64LE(data.readBigUInt64LE(offset) + delta, offset);
      };
      if (address.equals(creditDraw)) {
        const startTime = bn(Number(clock) - 7 * 24 * 60 * 60 - 60);
        (await program.coder.accounts.encode("creditDraw", { ...aged, startTime })).copy(data);
      } else if (address.equals(collateralStrategy)) {
        const deployedPrincipal = positionState.deployedPrincipal.add(bn(Number(shifted)));
        (await program.coder.accounts.encode("collateralStrategy", { ...positionState, deployedPrincipal })).copy(data);
      } else if (address.equals(poolVault)) {
        updateTokenBalance(-shifted, AccountLayout.offsetOf("amount")!);
      } else if (address.equals(reserveLiquiditySupply) || address.equals(strategyCollateralVault)) {
        updateTokenBalance(shifted, AccountLayout.offsetOf("amount")!);
      } else if (address.equals(reserveCollateralMint)) {
        updateTokenBalance(shifted, MintLayout.offsetOf("supply")!);
      }
      await writeFile(join(fixtures, `${address}.json`), JSON.stringify({
        pubkey: address.toBase58(),
        account: { ...account, data: [data.toString("base64"), "base64"], owner: account.owner.toBase58(), rentEpoch: 0 },
      }));
    }
    await stop?.();
    await startValidator(join(root, "under-liquid-ledger"), fixtures);
    await assertConservation(148n, 0n, 8n);
    await program.methods.freezeCreditDefault().accountsPartial({ creditDraw, creditLine }).rpc();
    const settle = () => program.methods.settleCreditDefault().accountsPartial({
      creditDraw, creditLine, userStake, stakePool, poolVault, lendingPool, lendingVault,
    }).rpc();
    const snapshot = async () => (await connection.getMultipleAccountsInfo([
      creditDraw, creditLine, userStake, otherStake, otherUsdc, stakePool, poolVault, lendingPool, lendingVault,
    ])).map((account) => account!.data.toString("base64"));
    const before = await snapshot();
    await expectError(settle, "CollateralDeployedInsufficientLiquidity");
    assert.deepEqual(await snapshot(), before);
    await recall(148, guardian);
    await assertConservation(0n, 0n, 8n);
    await settle();
    assert.equal(u64((await fetchStake(userStake)).stakedAmount), 30n);
    assert.equal(u64((await fetchStake(otherStake)).stakedAmount), 100n);
    assert.equal(await balance(otherUsdc), 0n);
    assert.equal(await balance(lendingVault), 1_000n);
    assert.equal(u64((await program.account.lendingPool.fetch(lendingPool) as any).activePrincipal), 0n);
    assert.property((await program.account.creditDraw.fetch(creditDraw) as any).state, "defaulted");
    await assertConservation(0n, 0n, 8n);
  });
});
