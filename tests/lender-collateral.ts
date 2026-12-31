import * as anchor from "@coral-xyz/anchor";
import {
  AccountLayout, createAccount, createMint, createMintToInstruction, getAccount, MintLayout, mintTo,
} from "@solana/spl-token";
import {
  Connection, Keypair, LAMPORTS_PER_SOL, PublicKey, SYSVAR_CLOCK_PUBKEY, SystemProgram, Transaction,
} from "@solana/web3.js";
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
const lenderPosition = (lender: PublicKey) =>
  pda("lender_position", lendingPool.toBuffer(), lender.toBuffer());
const bn = (n: number) => new anchor.BN(n);
const u64 = (n: anchor.BN) => BigInt(n.toString());
const MIN_LIQUID_BUFFER = 20n;
const wsReady = () => new Promise<boolean>((done) => {
  const socket = connect(29700, "127.0.0.1");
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

describe("lender withdrawals with collateral deployment", () => {
  const payer = Keypair.generate();
  const allocator = Keypair.generate();
  const guardian = Keypair.generate();
  const poolAuthority = Keypair.generate();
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
  let funded = 0n;

  async function startValidator(ledger: string, fixtures?: string) {
    connection = new Connection("http://127.0.0.1:29699", "confirmed");
    const validator = spawn("solana-test-validator", [
      "--ledger", ledger, "--rpc-port", "29699", "--faucet-port", "29601", "--gossip-port", "29602",
      "--dynamic-port-range", "30400-30450", "--mint", payer.publicKey.toBase58(),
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
      if (stopped || Date.now() > readyBy) throw new Error(`Lender-collateral validator did not start: ${diagnostics}`);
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
  const deploy = (amount: number) =>
    program.methods.deployCollateral(bn(amount)).accountsPartial({
      position: position(), creditConfig, lendingPool, allocator: allocator.publicKey,
    }).signers([allocator]).rpc();
  const recall = (amount: number, signer = allocator) => program.methods.recallCollateral(bn(amount))
    .accountsPartial({ position: position(), caller: signer.publicKey, creditConfig })
    .signers(signer === payer ? [] : [signer]).rpc();
  const draw = (product: string, amount: number) =>
    program.methods.agentDrawCredit(bn(amount), 2, bn(1), product)
      .accountsPartial({
        creditConfig, lendingPool, lendingVault, stakePool, poolVault, userStake, creditLine, mandate,
        owner: owner.publicKey, agent: agent.publicKey, merchant: merchant.publicKey, merchantUsdc,
        creditDraw: drawAddress(product),
      }).signers([agent]).rpc();
  const repay = (product: string, amount: number) =>
    program.methods.repayCreditDraw(bn(amount)).accountsPartial({
      owner: owner.publicKey, ownerUsdc, creditDraw: drawAddress(product), creditLine,
      lendingPool, lendingVault,
    }).signers([owner]).rpc();
  const withdraw = (amount: number) => program.methods.withdrawLendingPool(bn(amount)).accountsPartial({
    lendingPool, lendingVault, lender: payer.publicKey, lenderUsdc: providerUsdc,
    lenderPosition: lenderPosition(payer.publicKey),
  }).rpc();
  const unstakeOther = (amount: number) => program.methods.unstakeUsdc(bn(amount))
    .accountsPartial({ user: other.publicKey, userUsdc: otherUsdc, userStake: otherStake })
    .signers([other]).rpc();
  const redemptionAdjustment = (adjustment: number) => mock.methods.setRedemptionAdjustment(bn(adjustment))
    .accountsPartial({ reserve: approvedReserve, authority: payer.publicKey }).rpc();
  const fetchStrategy = () => program.account.collateralStrategy.fetch(collateralStrategy) as Promise<any>;
  const fetchLending = () => program.account.lendingPool.fetch(lendingPool) as Promise<any>;
  const fetchStakePool = () => program.account.stakePool.fetch(stakePool) as Promise<any>;
  const fetchShares = async () => u64((await program.account.lenderPosition.fetch(lenderPosition(payer.publicKey)) as any).shares);
  const balance = async (address: PublicKey) => (await getAccount(connection, address)).amount;

  async function assertStakeFloor() {
    const [strategy, lending, vault] = await Promise.all([fetchStrategy(), fetchLending(), balance(poolVault)]);
    if (u64(strategy.deployedPrincipal) > 0n || u64(strategy.unacknowledgedLoss) > 0n) {
      const floor = u64(lending.activePrincipal) + MIN_LIQUID_BUFFER;
      assert.isTrue(vault >= floor, `stake vault ${vault} is below floor ${floor}`);
    }
  }

  async function assertLendingConservation() {
    const pool = await fetchLending();
    const liquidity = u64(pool.totalLiquidity);
    const active = u64(pool.activePrincipal);
    const badDebt = u64(pool.badDebt);
    const withdrawn = u64(pool.totalWithdrawn);
    const vault = await balance(lendingVault);
    assert.equal(liquidity + active + badDebt + withdrawn, funded, "lending principal is conserved");
    assert.equal(vault, liquidity, "lending vault matches tracked liquid principal");
    assert.equal(u64(pool.totalShares), await fetchShares(), "only the funding lender holds shares");
  }

  async function assertStakeConservation(surplus = 0n) {
    const strategy = await fetchStrategy();
    const deployed = u64(strategy.deployedPrincipal);
    const loss = u64(strategy.unacknowledgedLoss);
    assert.equal(await balance(strategyCollateralVault), deployed);
    assert.equal(
      await balance(poolVault) + deployed + loss,
      u64((await fetchStakePool()).totalStaked) + surplus,
    );
  }

  before(async () => {
    root = await mkdtemp(join(tmpdir(), "relicpay-lender-collateral-"));
    await startValidator(join(root, "ledger"));
    await provider.sendAndConfirm(new Transaction().add(
      ...[agent, owner, other, guardian, poolAuthority, allocator].map((key) => SystemProgram.transfer({
        fromPubkey: payer.publicKey, toPubkey: key.publicKey, lamports: LAMPORTS_PER_SOL,
      })),
    ));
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
      ...governance, authority: poolAuthority.publicKey, creditConfig, lendingPool, lendingVault,
    }).signers([poolAuthority]).rpc();
    await program.methods.updateCreditConfig(8000, false).accountsPartial({ authority: payer.publicKey }).rpc();
    await program.methods.proposeCreditGuardian(guardian.publicKey)
      .accountsPartial({ authority: payer.publicKey }).rpc();
    await program.methods.acceptCreditGuardian().accountsPartial({ newGuardian: guardian.publicKey })
      .signers([guardian]).rpc();
    await program.methods.fundLendingPool(bn(1_000)).accountsPartial({
      provider: payer.publicKey, providerUsdc,
    }).rpc();
    funded = 1_000n;
    await program.methods.createAgentMandate({
      perPurchaseCap: bn(100), periodCap: bn(200), periodSeconds: bn(86400), maxPurchasesPerPeriod: 20,
      approvalThreshold: bn(0), expiresAt: bn(0), delegatedAllowance: bn(1), allowedMerchants: [merchant.publicKey],
    }).accountsPartial({ owner: owner.publicKey, agent: agent.publicKey, ownerUsdc }).signers([owner]).rpc();
    const generationAccount = pda("mandate_generation", mandate.toBuffer());
    const generation = (await program.account.mandateGeneration.fetch(generationAccount) as any).generation;
    await program.methods.authorizeAgentCredit(generation).accountsPartial({
      owner: owner.publicKey, mandate,
    }).signers([owner]).rpc();
    approvedReserve = PublicKey.findProgramAddressSync(
      [Buffer.from("reserve"), usdcMint.toBuffer()], mockKaminoProgram,
    )[0];
    reserveCollateralMint = await createMint(connection, payer, approvedReserve, null, 6);
    reserveLiquiditySupply = await createAccount(connection, payer, usdcMint, approvedReserve, Keypair.generate());
    await mock.methods.initializeReserve(false).accountsPartial({
      reserve: approvedReserve, authority: payer.publicKey, liquidityMint: usdcMint,
      collateralMint: reserveCollateralMint, reserveLiquiditySupply,
    }).rpc();
    await program.methods.initCollateralStrategy(allocator.publicKey, 7000, bn(Number(MIN_LIQUID_BUFFER)))
      .accountsPartial({
        authority: payer.publicKey, creditConfig, lendingPool, stakePool, collateralStrategy,
        strategyCollateralVault, approvedReserve, reserveCollateralMint, reserveLiquiditySupply,
      }).rpc();
  });

  after(async () => {
    try {
      await stop?.();
    } finally {
      if (root) await rm(root, { recursive: true, force: true });
    }
  });

  it("lets lenders withdraw only tracked liquid principal while collateral is deployed, without breaking the stake-vault floor", async () => {
    await draw("open-line", 70);
    await deploy(110);
    await assertStakeFloor();
    await assertLendingConservation();
    await assertStakeConservation();

    const lendingBefore = await fetchLending();
    const vaultBefore = await balance(poolVault);
    const deployedBefore = u64((await fetchStrategy()).deployedPrincipal);
    const sharesBefore = await fetchShares();
    assert.equal(u64(lendingBefore.totalLiquidity), 930n);
    assert.equal(u64(lendingBefore.activePrincipal), 70n);
    assert.equal(vaultBefore, 90n);
    assert.equal(deployedBefore, 110n);

    await expectError(() => withdraw(931), "InsufficientLendingLiquidity");
    await assertLendingConservation();
    assert.equal(await balance(poolVault), vaultBefore);
    assert.equal(u64((await fetchStrategy()).deployedPrincipal), deployedBefore);

    const lenderBefore = await balance(providerUsdc);
    const lendingVaultBefore = await balance(lendingVault);
    await withdraw(100);
    assert.equal(await balance(providerUsdc), lenderBefore + 100n);
    assert.equal(await balance(lendingVault), lendingVaultBefore - 100n);
    assert.equal(await balance(poolVault), vaultBefore, "lender withdrawal does not move stake-vault USDC");
    assert.equal(u64((await fetchStrategy()).deployedPrincipal), deployedBefore);
    const lendingAfter = await fetchLending();
    assert.equal(u64(lendingAfter.totalLiquidity), 830n);
    assert.equal(u64(lendingAfter.activePrincipal), 70n, "open credit principal stays locked");
    assert.equal(u64(lendingAfter.totalWithdrawn), 100n);
    assert.equal(await fetchShares(), sharesBefore - 100n);
    await expectError(() => withdraw(831), "InsufficientLendingLiquidity");
    await expectError(() => draw("floor-after-withdraw", 1), "CollateralDeployedInsufficientLiquidity");
    await assertStakeFloor();
    await assertLendingConservation();
    await assertStakeConservation();
  });

  it("blocks new draws after a recorded strategy loss and leaves lender withdrawals limited to remaining liquid principal", async () => {
    await redemptionAdjustment(-7);
    await recall(110, guardian);
    await redemptionAdjustment(0);
    const strategy = await fetchStrategy();
    assert.equal(u64(strategy.deployedPrincipal), 0n);
    assert.equal(u64(strategy.unacknowledgedLoss), 7n);
    await assertStakeConservation();

    const lendingBefore = await fetchLending();
    const sharesBefore = await fetchShares();
    const assetsBefore = u64(lendingBefore.totalLiquidity) + u64(lendingBefore.activePrincipal);
    await expectError(() => draw("blocked-by-loss", 1), "UnacknowledgedStrategyLoss");
    await expectError(() => deploy(1), "UnacknowledgedStrategyLoss");
    assert.equal(u64((await fetchLending()).totalLiquidity), u64(lendingBefore.totalLiquidity));
    assert.equal(u64((await fetchLending()).activePrincipal), u64(lendingBefore.activePrincipal));
    assert.equal(await fetchShares(), sharesBefore);
    assert.equal(
      u64((await fetchLending()).totalLiquidity) + u64((await fetchLending()).activePrincipal),
      assetsBefore,
      "strategy loss does not haircut lender share assets",
    );

    await expectError(() => withdraw(831), "InsufficientLendingLiquidity");
    const lenderBefore = await balance(providerUsdc);
    await withdraw(30);
    assert.equal(await balance(providerUsdc), lenderBefore + 30n);
    const lendingAfter = await fetchLending();
    assert.equal(u64(lendingAfter.totalLiquidity), 800n);
    assert.equal(u64(lendingAfter.activePrincipal), 70n);
    assert.equal(u64(lendingAfter.totalWithdrawn), 130n);
    await assertStakeFloor();
    await assertLendingConservation();
    await assertStakeConservation();
  });

  it("lets a guardian recall restore stake-vault liquidity for withdrawals without changing lender share accounting", async () => {
    await program.methods.acknowledgeStrategyLoss().accountsPartial({
      collateralStrategy, authority: payer.publicKey, stakePool, poolVault,
    }).preInstructions([
      createMintToInstruction(usdcMint, poolVault, payer.publicKey, 7n),
    ]).rpc();
    await assertStakeConservation();
    await deploy(110);
    await assertStakeFloor();
    await expectError(() => unstakeOther(1), "CollateralDeployedInsufficientLiquidity");

    const sharesBefore = await fetchShares();
    const lendingBefore = await fetchLending();
    await recall(110, guardian);
    assert.equal(u64((await fetchStrategy()).deployedPrincipal), 0n);
    assert.equal(await fetchShares(), sharesBefore);
    assert.equal(u64((await fetchLending()).totalLiquidity), u64(lendingBefore.totalLiquidity));
    assert.equal(u64((await fetchLending()).totalWithdrawn), u64(lendingBefore.totalWithdrawn));
    assert.equal(u64((await fetchLending()).badDebt), 0n);

    const otherBefore = await balance(otherUsdc);
    await unstakeOther(1);
    assert.equal(await balance(otherUsdc), otherBefore + 1n);
    await withdraw(50);
    const lendingAfter = await fetchLending();
    assert.equal(u64(lendingAfter.totalLiquidity), 750n);
    assert.equal(u64(lendingAfter.activePrincipal), 70n);
    assert.equal(u64(lendingAfter.totalWithdrawn), 180n);
    await mintTo(connection, payer, usdcMint, ownerUsdc, payer, 70n);
    await repay("open-line", 70);
    const repaid = await fetchLending();
    assert.equal(u64(repaid.activePrincipal), 0n);
    assert.equal(u64(repaid.totalLiquidity), 820n);
    await assertLendingConservation();
    await assertStakeConservation();
  });

  it("keeps lender share value unchanged when an under-liquid default fails, then applies bad-debt accounting after guardian recall", async () => {
    await program.methods.stakeUsdc(bn(1)).accountsPartial({
      user: other.publicKey, userUsdc: otherUsdc,
    }).signers([other]).rpc();
    await draw("overdue", 70);
    await deploy(40);
    const creditDraw = drawAddress("overdue");
    const aged = await program.account.creditDraw.fetch(creditDraw) as any;
    const clock = (await connection.getAccountInfo(SYSVAR_CLOCK_PUBKEY))!.data.readBigInt64LE(32);
    const positionState = await fetchStrategy();
    const fixtures = join(root, "under-liquid");
    await mkdir(fixtures);
    const keys = [
      usdcMint, stakePool, poolVault, lendingPool, lendingVault, creditConfig, collateralStrategy,
      strategyCollateralVault, approvedReserve, reserveCollateralMint, reserveLiquiditySupply,
      creditDraw, creditLine, userStake, otherStake, otherUsdc, guardian.publicKey,
      lenderPosition(payer.publicKey), providerUsdc, ownerUsdc, merchantUsdc, mandate,
    ];
    const accounts = await connection.getMultipleAccountsInfo(keys);
    const shifted = 150n;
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

    const sharesBefore = await fetchShares();
    const lendingBefore = await fetchLending();
    const lendingVaultBefore = await balance(lendingVault);
    const stakeVaultBefore = await balance(poolVault);
    await program.methods.freezeCreditDefault().accountsPartial({ creditDraw, creditLine }).rpc();
    const settle = () => program.methods.settleCreditDefault().accountsPartial({
      creditDraw, creditLine, userStake, stakePool, poolVault, lendingPool, lendingVault,
    }).rpc();
    await expectError(settle, "CollateralDeployedInsufficientLiquidity");
    const lendingFailed = await fetchLending();
    assert.equal(await fetchShares(), sharesBefore);
    assert.equal(u64(lendingFailed.totalLiquidity), u64(lendingBefore.totalLiquidity));
    assert.equal(u64(lendingFailed.activePrincipal), u64(lendingBefore.activePrincipal));
    assert.equal(u64(lendingFailed.totalWithdrawn), u64(lendingBefore.totalWithdrawn));
    assert.equal(u64(lendingFailed.badDebt), u64(lendingBefore.badDebt));
    assert.equal(await balance(lendingVault), lendingVaultBefore);
    assert.equal(await balance(poolVault), stakeVaultBefore);

    await recall(Number(u64((await fetchStrategy()).deployedPrincipal)), guardian);
    await settle();
    const lendingSettled = await fetchLending();
    const recovered = 70n;
    assert.equal(u64(lendingSettled.activePrincipal), 0n);
    assert.equal(u64(lendingSettled.badDebt), 0n, "full collateral recovery writes off no bad debt");
    assert.equal(u64(lendingSettled.totalLiquidity), u64(lendingBefore.totalLiquidity) + recovered);
    assert.equal(u64(lendingSettled.totalWithdrawn), u64(lendingBefore.totalWithdrawn));
    assert.equal(await fetchShares(), sharesBefore, "full recovery leaves share count unchanged");
    assert.equal(
      u64(lendingSettled.totalLiquidity) + u64(lendingSettled.activePrincipal),
      u64(lendingBefore.totalLiquidity) + u64(lendingBefore.activePrincipal),
      "share assets stay at face value after a fully recovered default",
    );
    await withdraw(100);
    assert.equal(u64((await fetchLending()).totalWithdrawn), u64(lendingBefore.totalWithdrawn) + 100n);
    await assertLendingConservation();
  });
});
