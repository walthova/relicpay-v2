import argparse
import json
import sys
import time

import torch
from transformers import AutoModelForCausalLM, AutoTokenizer


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", required=True)
    parser.add_argument("--device", choices=("cuda", "cpu"), default="cuda")
    args = parser.parse_args()
    if args.device == "cuda" and not torch.cuda.is_available():
        raise RuntimeError("CUDA requested but not available")

    tokenizer = AutoTokenizer.from_pretrained(args.model, local_files_only=True)
    model = AutoModelForCausalLM.from_pretrained(
        args.model,
        local_files_only=True,
        use_safetensors=True,
        dtype=torch.float16 if args.device == "cuda" else torch.float32,
    ).to(args.device).eval()

    def infer(prompt):
        start = time.perf_counter()
        text = tokenizer.apply_chat_template(
            [{"role": "user", "content": prompt}], tokenize=False, add_generation_prompt=True
        )
        inputs = tokenizer(text, return_tensors="pt", truncation=True, max_length=256).to(args.device)
        with torch.inference_mode():
            tokens = model.generate(**inputs, max_new_tokens=16, do_sample=False, pad_token_id=tokenizer.eos_token_id)
        completion = tokenizer.decode(tokens[0, inputs.input_ids.shape[1]:], skip_special_tokens=True)
        if args.device == "cuda":
            torch.cuda.synchronize()
        return {"text": completion, "inferenceMs": (time.perf_counter() - start) * 1000}

    infer("Say hello.")
    print(json.dumps({
        "ready": True, "device": torch.cuda.get_device_name() if args.device == "cuda" else "CPU",
        "torch": torch.__version__, "cuda": torch.version.cuda,
    }), flush=True)
    for line in sys.stdin:
        try:
            print(json.dumps(infer(json.loads(line)["prompt"])), flush=True)
        except Exception as error:
            print(json.dumps({"error": str(error)}), flush=True)


if __name__ == "__main__":
    main()
