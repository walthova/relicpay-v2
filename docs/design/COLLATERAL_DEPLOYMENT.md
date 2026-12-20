# Collateral deployment accounting v0

**Status: Not live, localnet only, unaudited.** This is stake-pool accounting
against one approved mock reserve, separate from the BNPL escrow adapter.
No real market or live yield is enabled. The yield agent is in development.

## Roles and custody

- The credit authority initializes the singleton `CollateralStrategy` and
  becomes its authority. This stored strategy authority does not rotate with
  the credit authority. It sets the cap, liquid buffer and deployment pause,
  proposes or cancels allocator replacements, and acknowledges resolved losses.
- The proposed allocator must sign to accept the role. Acceptance clears the
  proposal and advances the allocator epoch. The allocator must differ from the
  stored strategy authority, current credit and lending-pool authorities, and
  current credit guardian at initialization, proposal, acceptance and deployment.
- Only the allocator may deploy. The allocator, current credit guardian and
  strategy authority may recall, even if credit or deployments are paused.
  The guardian can also pause credit, which stops deployments.

Deposits move USDC from the canonical stake vault into the approved mock
reserve. Reserve units are held in a dedicated, stake-pool-controlled token PDA.
Recalls burn those units and can return USDC only to the same stake vault. The
reserve and program are pinned; there is no allocator-controlled beneficiary.
`StakePool` and `UserStake` account layouts are unchanged.

## Limits and defaults

At deployment, proposed deployed principal must be at most
`floor(total_staked * max_deployed_bps / 10_000)`. The cap is an admission check;
later withdrawals or lower limits can put an existing position over the cap,
which blocks additional deployment until the position is in bounds.

The liquidity floor is `lending_pool.active_principal + min_liquid_buffer`.
After a deployment, the liquid stake vault must cover that full amount. While
principal is deployed, new draws and unstakes must also preserve the floor using
post-operation balances. Unstakes preserve it during an unresolved loss too.
The floor is global: one large borrower can reduce deployment headroom for
everyone. It protects active debt, not simultaneous withdrawals of all
outstanding stake; larger unstakes can require a prior recall.

Default still freezes the affected credit line first. The permissionless
settlement then transfers the lesser of outstanding draw principal and the
borrower's recorded stake from the liquid vault, without a reserve CPI.
If the vault cannot cover the whole recovery, settlement fails with
`CollateralDeployedInsufficientLiquidity` and leaves the frozen line, draw,
vault balances and other stakers unchanged. A caller can retry after a recall
or liquidity restoration. An unstake that cannot cover principal or preserve
the floor fails explicitly as well; simulated rewards can be deferred.

## Losses and rewards

The mock issues one reserve unit per USDC base unit deposited. On recall, the
strategy reduces deployed principal by the units burned and measures the actual
USDC returned. A shortfall accumulates in `unacknowledged_loss` and blocks new
deployments and credit draws. Excess returned USDC is included in cumulative
`realized_rewards` but never credited to staked principal. The existing simulated
reward rules still apply to payments from liquid vault surplus.

The v0 loss policy is record and block. It does not haircut user balances or
allocate the loss across stakers. To acknowledge and clear the loss, first recall
remaining deployed principal and restore the liquid vault to at least total
recorded stake, topping it up as needed. If recapitalization is unavailable,
the block stays in place. While a loss remains unresolved, adequate liquidity
for every staker is not assured.

For mock-controlled flows, liquid USDC plus deployed principal plus recorded
loss equals staked principal plus unpaid reward surplus. Direct transfers into
the vault add backing but not stake; an external top-up can restore a loss.

Before any devnet use, review authorization and custody, define a real reserve
adapter and exchange-rate accounting, validate reserve liquidity and failure
handling, and review loss resolution and governance. Keep deployment disabled on
devnet until then.
