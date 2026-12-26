#!/usr/bin/env python3
"""Strocasso Track B 流式 diffusion sidecar（审稿 P9）。

协议：stdin 一个 DiffusionRequest JSON → stdout JSONL：
  {"type":"progress","step":k,"total":n,"png_base64":...} … {"type":"artifact",...}
子命令：diffuse | version。

后端：
- 缺省 stub_stream_v1：确定性渐进帧（纯 stdlib PNG，noise→target 随 step 收敛），
  无需 GPU/模型，供管线/回放验证。
- STROCASSO_DIFFUSION=real：diffusers LCM/SDXL-Turbo img2img，callback_on_step_end
  逐 step 解码 latent 推帧（StreamDiffusion 式流式）。需 GPU/模型 + base image。

环境（home 零写入）：HF_HOME 由调用方设置；HF_ENDPOINT 缺省 hf-mirror.com。
确定性：stub 固定 seed → 位级一致；real 不承诺跨平台位级一致（C-10 measured 重算/取回）。
"""
import base64
import json
import os
import random
import struct
import sys
import zlib

os.environ.setdefault("HF_ENDPOINT", "https://hf-mirror.com")


def emit(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()


def fail(msg):
    emit({"type": "error", "error": str(msg)})
    sys.exit(1)


def png_bytes(w, h, rows):
    """纯 stdlib PNG 编码（8-bit RGB，filter 0）。rows: list[bytearray(w*3)]。"""
    def chunk(typ, data):
        return (
            struct.pack(">I", len(data))
            + typ
            + data
            + struct.pack(">I", zlib.crc32(typ + data) & 0xFFFFFFFF)
        )

    raw = b"".join(b"\x00" + bytes(row) for row in rows)
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )


def b64(data):
    return base64.b64encode(data).decode("ascii")


def stub_stream(req):
    """确定性渐进帧：noise → target 颜色随 step 收敛。无 GPU/模型。"""
    seed = int(req.get("seed", 0))
    region = req.get("region", {})
    w = max(8, min(64, int(region.get("w", 64) or 64)))
    h = max(8, min(64, int(region.get("h", 64) or 64)))
    total = 4
    tr, tg, tb = (seed * 37) % 256, (seed * 71) % 256, (seed * 113) % 256
    last = None
    for step in range(1, total + 1):
        rng = random.Random(seed * 1000 + step)
        t = step / total
        rows = []
        for _y in range(h):
            row = bytearray()
            for _x in range(w):
                n = rng.randrange(256)
                row.append(int(n * (1 - t) + tr * t))
                row.append(int(n * (1 - t) + tg * t))
                row.append(int(n * (1 - t) + tb * t))
            rows.append(row)
        last = png_bytes(w, h, rows)
        emit({"type": "progress", "step": step, "total": total, "png_base64": b64(last)})
    emit(
        {
            "type": "artifact",
            "artifact_ref": f"sidecar://diffusion/stub/{seed}",
            "png_base64": b64(last),
            "metadata": {
                "worker": "stub_stream_v1",
                "seed": seed,
                "prompt": req.get("prompt", ""),
                "region": region,
            },
        }
    )


def real_stream(req):
    """diffusers LCM/SDXL-Turbo img2img，callback 逐 step 推帧。需 GPU/模型 + base image。"""
    try:
        import io

        import torch
        from diffusers import AutoPipelineForImage2Image, LCMScheduler
        from PIL import Image
    except Exception as e:  # noqa: BLE001
        fail(f"real backend unavailable (pip install diffusers torch pillow): {e}")
    model = os.environ.get("STROCASSO_DIFFUSION_MODEL", "stabilityai/sdxl-turbo")
    base_ref = req.get("base_image_ref")
    if not base_ref or not os.path.exists(base_ref):
        fail("real backend requires base_image_ref (path to base image)")
    device = "cuda" if torch.cuda.is_available() else "cpu"
    dtype = torch.float16 if device == "cuda" else torch.float32
    pipe = AutoPipelineForImage2Image.from_pretrained(model, torch_dtype=dtype)
    pipe.scheduler = LCMScheduler.from_config(pipe.scheduler.config)
    pipe = pipe.to(device)
    base = Image.open(base_ref).convert("RGB")
    total = int(os.environ.get("STROCASSO_DIFFUSION_STEPS", "4"))
    state = {"step": 0, "last": None}

    def callback(_pipe, _i, _t, kwargs):
        latents = kwargs["latents"]
        img = _pipe.numpy_to_pil(_pipe.decode_latents(latents.detach()))[0]
        buf = io.BytesIO()
        img.save(buf, format="PNG")
        state["step"] += 1
        state["last"] = buf.getvalue()
        emit(
            {
                "type": "progress",
                "step": state["step"],
                "total": total,
                "png_base64": b64(state["last"]),
            }
        )
        return kwargs

    result = pipe(
        prompt=req.get("prompt", ""),
        image=base,
        num_inference_steps=total,
        guidance_scale=0.0,
        callback_on_step_end=callback,
        generator=torch.Generator(device=device).manual_seed(int(req.get("seed", 0))),
    )
    buf = io.BytesIO()
    result.images[0].save(buf, format="PNG")
    final = buf.getvalue()
    emit(
        {
            "type": "artifact",
            "artifact_ref": f"sidecar://diffusion/{model}/{req.get('seed', 0)}",
            "png_base64": b64(final),
            "metadata": {"worker": "real_lcm_v1", "model": model, "device": device},
        }
    )


def main():
    subcmd = sys.argv[1] if len(sys.argv) > 1 else "diffuse"
    if subcmd == "version":
        emit({"version": "sidecar_diffusion_v1"})
        return
    try:
        req = json.load(sys.stdin)
    except Exception as e:  # noqa: BLE001
        fail(f"bad request JSON: {e}")
    if os.environ.get("STROCASSO_DIFFUSION") == "real":
        real_stream(req)
    else:
        stub_stream(req)


if __name__ == "__main__":
    main()