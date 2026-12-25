"""A0.5 LLM actor：OpenAI 兼容客户端（凭据运行时从 pi models.json 读取，不硬编码）+ 策略循环。"""
import base64, json, os, re, urllib.request

PROVIDER = os.environ.get("STROCASSO_LLM_PROVIDER", "alibailian")
MODEL = os.environ.get("STROCASSO_LLM_MODEL", os.environ.get("PI_MODEL", "qwen4-max"))

def _provider():
    if os.environ.get("STROCASSO_LLM_BASE_URL") and os.environ.get("STROCASSO_LLM_KEY"):
        return os.environ["STROCASSO_LLM_BASE_URL"], os.environ["STROCASSO_LLM_KEY"]
    p = os.path.expanduser("~/.pi/agent/models.json")
    d = json.load(open(p))["providers"][PROVIDER]
    return d["baseUrl"], d["apiKey"]

def chat(messages, temperature=0.2, max_tokens=2000, image_png=None):
    base, key = _provider()
    if image_png is not None:
        last = messages[-1]
        b64 = base64.b64encode(image_png).decode()
        messages = messages[:-1] + [{"role": "user", "content": [
            {"type": "text", "text": last["content"]},
            {"type": "image_url", "image_url": {"url": f"data:image/png;base64,{b64}"}},
        ]}]
    body = json.dumps({"model": MODEL, "messages": messages,
                       "temperature": temperature, "max_tokens": max_tokens,
                       "enable_thinking": False}).encode()
    req = urllib.request.Request(base.rstrip("/") + "/chat/completions", data=body,
                                 headers={"Content-Type": "application/json",
                                          "Authorization": f"Bearer {key}"})
    for attempt in range(3):
        try:
            with urllib.request.urlopen(req, timeout=180) as r:
                d = json.loads(r.read())
            usage = d.get("usage", {})
            return d["choices"][0]["message"]["content"], usage.get("total_tokens", 0)
        except Exception as e:
            if attempt == 2:
                raise
    raise RuntimeError("unreachable")

def extract_action(text):
    m = re.search(r"```(?:json)?\s*(\{.*?\})\s*```", text, re.S)
    cand = m.group(1) if m else None
    if cand is None:
        i = text.find("{")
        if i < 0:
            return None
        depth = 0
        for j in range(i, len(text)):
            if text[j] == "{": depth += 1
            elif text[j] == "}":
                depth -= 1
                if depth == 0:
                    cand = text[i:j + 1]
                    break
    try:
        return json.loads(cand)
    except Exception:
        return None

def ask_probes(questions, context_text, image_png=None):
    msg = [{"role": "system", "content": "你是场景状态判断器。仅输出纯 JSON 布尔数组，如 [true,false,true]，顺序对应问题。不要对象、不要解释。不知道就猜 false。"},
           {"role": "user", "content": context_text + "\n\n问题：\n" +
            "\n".join(f"{i+1}. {q['q']}" for i, q in enumerate(questions))}]
    try:
        text, _ = chat(msg, temperature=0.0, max_tokens=500, image_png=image_png)
        m = re.search(r"\[.*\]", text, re.S)
        arr = json.loads(m.group(0)) if m else []
        out = []
        for x in arr[:len(questions)]:
            if isinstance(x, bool):
                out.append(x)
            elif isinstance(x, dict):
                v = x.get("answer", x.get("value"))
                out.append(v is True or str(v).lower() in ("true", "是", "yes"))
            else:
                out.append(str(x).lower() in ("true", "是", "yes"))
        return out if len(out) == len(questions) else None
    except Exception:
        return None
