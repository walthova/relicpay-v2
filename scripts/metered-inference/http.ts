import { spawn } from "node:child_process";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { createServer, IncomingMessage } from "node:http";
import { AddressInfo } from "node:net";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { Program } from "@coral-xyz/anchor";
import { PublicKey } from "@solana/web3.js";
import type { Relicpay } from "../../target/types/relicpay";
import { CHANNEL_PROGRAM, decodeChannel, pda, RELICPAY, SignedVoucher, verifyVoucher } from "./channel";

type Output = { text: string; inferenceMs: number };
export type Infer = (prompt: string) => Promise<Output>;
export type Session = {
  channel: PublicKey; mandate: PublicKey; owner: PublicKey; signer: PublicKey; generation: string;
};
type Options = {
  program: Program<Relicpay>; owner: PublicKey; merchant: PublicKey; mint: PublicKey;
  price: bigint; sessions: Session[]; infer: Infer;
};

export async function startModel(python: string, model: string, device: string) {
  const worker = spawn(python, [join(__dirname, "model.py"), "--model", model, "--device", device], {
    stdio: ["pipe", "pipe", "inherit"],
  });
  const output = createInterface({ input: worker.stdout })[Symbol.asyncIterator]();
  const failed = new Promise<never>((_, reject) => {
    worker.once("error", reject);
    worker.stdin.once("error", reject);
    worker.once("exit", (code) => reject(new Error(`Model worker exited: ${code}`)));
  });
  async function read() {
    const line = await Promise.race([output.next(), failed]);
    if (line.done) throw new Error("Model worker closed stdout");
    const result = JSON.parse(line.value);
    if (result.error) throw new Error(result.error);
    return result;
  }
  try {
    const modelInfo = await read();
    if (!modelInfo.ready) throw new Error("Model worker did not report readiness");
    let queue = Promise.resolve<unknown>(undefined);
    const infer: Infer = prompt => {
      const next = queue.then(() => {
        worker.stdin.write(JSON.stringify({ prompt }) + "\n");
        return read();
      });
      queue = next.catch(() => undefined);
      return next;
    };
    return { modelInfo, infer, close: () => worker.kill() };
  } catch (error) {
    worker.kill();
    throw error;
  }
}

class Rejected extends Error {
  constructor(readonly status: number, message: string) { super(message); }
}

async function readPrompt(req: IncomingMessage): Promise<string> {
  const body: Buffer[] = [];
  let length = 0;
  for await (const chunk of req) {
    length += chunk.length;
    if (length > 4096) throw new Rejected(413, "Body too large");
    body.push(chunk);
  }
  let prompt: unknown;
  try { ({ prompt } = JSON.parse(Buffer.concat(body).toString())); } catch { throw new Rejected(400, "Expected JSON"); }
  if (typeof prompt !== "string" || !prompt.trim() || prompt.length > 1024) throw new Rejected(400, "Invalid prompt");
  return prompt;
}

export async function startInference(options: Options) {
  const { program, owner, merchant, mint, price, infer } = options;
  const payment = { amount: price.toString(), currency: mint.toBase58(), recipient: merchant.toBase58(), unitType: "request" };
  const sessionChallenge = { id: randomUUID(), method: "solana", intent: "session" };
  const sessionRequest = { amount: payment.amount, currency: payment.currency, methodDetails: {
    channelProgram: CHANNEL_PROGRAM.toBase58(), decimals: 6, network: "localnet",
  }, recipient: payment.recipient, unitType: payment.unitType };
  const challenges = new Map<string, { promptHash: string; expires: number }>();
  const sessions = new Map(options.sessions.map(s => [s.channel.toBase58(), { ...s, accepted: BigInt(0), pending: false }]));
  const connection = program.provider.connection;
  if (!/^http:\/\/(127\.0\.0\.1|localhost):[0-9]+\/?$/.test(connection.rpcEndpoint)) {
    throw new Error("The inference demo requires loopback localnet");
  }

  async function acceptVoucher(authorization: string) {
    let proof: SignedVoucher;
    try {
      const credential = JSON.parse(Buffer.from(authorization.slice(8), "base64url").toString());
      if (credential.id !== sessionChallenge.id || credential.method !== sessionChallenge.method
        || credential.intent !== sessionChallenge.intent || credential.payload.action !== "voucher") throw new Error();
      proof = credential.payload.voucher;
    } catch { throw new Rejected(402, "Expected a session voucher"); }
    const session = sessions.get(proof?.voucher?.channelId);
    if (!session || session.pending) throw new Rejected(402, "Unknown or busy session");
    session.pending = true;
    try {
      let amount: bigint;
      try { ({ amount } = verifyVoucher(proof, session.channel, session.signer)); }
      catch { throw new Rejected(402, "Invalid session voucher"); }
      const generationPda = pda(RELICPAY, "mandate_generation", session.mandate.toBuffer());
      const [channelInfo, mandateInfo, generationInfo] = (await connection.getMultipleAccountsInfoAndContext(
        [session.channel, session.mandate, generationPda], "confirmed",
      )).value;
      if (!mandateInfo?.owner.equals(RELICPAY) || !generationInfo?.owner.equals(RELICPAY)) {
        throw new Rejected(402, "Mandate is no longer active");
      }
      const mandate = program.coder.accounts.decode("agentMandate", mandateInfo.data);
      const generation = program.coder.accounts.decode("mandateGeneration", generationInfo.data);
      if (mandate.revoked || generation.generation.toString() !== session.generation
        || !mandate.owner.equals(session.owner) || !mandate.agent.equals(session.signer)
        || (!mandate.expiresAt.isZero() && mandate.expiresAt.toNumber() <= Math.floor(Date.now() / 1000))) {
        throw new Rejected(402, "Mandate is no longer active");
      }
      if (!channelInfo) throw new Rejected(402, "Channel is not active");
      const channel = decodeChannel(channelInfo);
      if (channel.status !== 0 || !channel.payer.equals(session.mandate) || !channel.signer.equals(session.signer)
        || !channel.merchant.equals(merchant) || !channel.mint.equals(mint) || amount > channel.deposit
        || channel.settled > session.accepted || amount !== session.accepted + price) {
        throw new Rejected(402, "Channel or cumulative amount mismatch");
      }
      session.accepted = amount;
      return { ...payment, channelId: session.channel.toBase58(), cumulativeAmount: amount.toString() };
    } finally {
      session.pending = false;
    }
  }

  const service = createServer(async (req, res) => {
    const send = (status: number, body: unknown) => {
      res.statusCode = status;
      res.setHeader("Content-Type", "application/json");
      res.end(JSON.stringify(body));
    };
    try {
      const sessionMode = req.url === "/infer/session";
      if (req.method !== "POST" || (!sessionMode && req.url !== "/infer/per-call")) return send(404, { error: "Not found" });
      const started = performance.now();
      const prompt = await readPrompt(req);
      let receipt: Record<string, string>;
      if (sessionMode) {
        if (!req.headers.authorization?.startsWith("Payment ")) {
          const request = Buffer.from(JSON.stringify(sessionRequest)).toString("base64url");
          const { id, method, intent } = sessionChallenge;
          res.setHeader("WWW-Authenticate", `Payment id="${id}", method="${method}", intent="${intent}", request="${request}"`);
          return send(402, { ...sessionChallenge, request: sessionRequest });
        }
        receipt = await acceptVoucher(req.headers.authorization);
      } else {
        const nonce = req.headers["x-relicpay-order"];
        const now = Date.now();
        const promptHash = createHash("sha256").update(prompt).digest("hex");
        if (typeof nonce !== "string") {
          for (const [id, challenge] of challenges) if (challenge.expires <= now) challenges.delete(id);
          if (challenges.size >= 1024) throw new Rejected(503, "Too many pending orders");
          const order = randomBytes(16).toString("hex");
          challenges.set(order, { promptHash, expires: now + 120_000 });
          return send(402, { ...payment, order });
        }
        const challenge = challenges.get(nonce);
        if (!challenge || challenge.expires <= now || challenge.promptHash !== promptHash) throw new Rejected(402, "Invalid order");
        const agreement = pda(RELICPAY, "agreement", owner.toBuffer(), Buffer.from(nonce));
        const account = await program.account.bnplAgreement.fetchNullable(agreement, "confirmed");
        if (!account?.state.completed || !account.merchantWithdrawn || !account.usdcMint.equals(mint)
          || !account.merchant.equals(merchant) || account.totalPrice.toString() !== price.toString()
          || challenges.get(nonce) !== challenge) throw new Rejected(402, "Order has not fully settled or was already used");
        challenges.delete(nonce);
        receipt = { ...payment, agreement: agreement.toBase58() };
      }
      const verificationMs = performance.now() - started;
      const output = await infer(prompt);
      res.setHeader("Payment-Receipt", Buffer.from(JSON.stringify(receipt)).toString("base64url"));
      send(200, { ...output, verificationMs, receipt });
    } catch (error) {
      if (error instanceof Rejected) return send(error.status, { error: error.message });
      console.error(error);
      send(503, { error: "Inference or payment backend unavailable" });
    }
  });
  await new Promise<void>((resolve, reject) => {
    service.once("error", reject);
    service.listen(0, "127.0.0.1", resolve);
  });
  return {
    url: `http://127.0.0.1:${(service.address() as AddressInfo).port}`,
    close: () => new Promise<void>((resolve, reject) => service.close(error => error ? reject(error) : resolve())),
  };
}
