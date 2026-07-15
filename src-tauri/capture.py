"""
capture.py 的 spike 版本 — 输出到 stdout 而非文件。
用于验证 PyInstaller 打包后 stdout 通道是否正常工作。

用法:
    mitmdump -s capture_stdout.py --listen-port 5678 -q
"""

import hashlib
import json
import os
import site
import sys
import threading
import time
from urllib.parse import parse_qs, urlparse
from urllib.request import Request, urlopen

# 兼容独立打包的 mitmproxy 二进制
try:
    for _sp in site.getsitepackages():
        if _sp not in sys.path:
            sys.path.insert(0, _sp)
except Exception:
    pass

try:
    from gmssl import sm2 as _sm2
except ImportError:
    _sm2 = None

from mitmproxy import http

# ── 配置 ──────────────────────────────────────────────
TARGET_URL = "https://open.work.weixin.qq.com/chatdata/"
FORWARD_URL = "http://192.168.1.20:60053/api/psc/ai/rpa/decrypt/markDecrypted"
SECRET = "rpa!038sj"
PUBLIC_KEY = "04124f2b2b7c9247d150e0e05fbed006d06865cc966cbdf9d370a982382be479ce3f97ebf7cb2dfa2c2351f97f6e231a7c935fcb64faf9df00dbc14cd56d3b5e58"
# ─────────────────────────────────────────────────────


def _emit(obj: dict):
    """输出一行 JSON 到 stdout，Tauri 后端通过 BufReader 读取。"""
    print(json.dumps(obj, ensure_ascii=False), flush=True)


def _md5_hex(text: str) -> str:
    return hashlib.md5(text.encode("utf-8")).hexdigest()


def _create_rpa_sign() -> str | None:
    if _sm2 is None:
        return None
    ts = int(time.time() * 1000)
    payload = {"secretMd5": _md5_hex(SECRET), "timestamp": str(ts)}
    plaintext = json.dumps(payload, separators=(",", ":"))
    crypt = _sm2.CryptSM2(public_key=PUBLIC_KEY, private_key="")
    encrypted = crypt.encrypt(plaintext.encode("utf-8"))
    encrypted_hex = encrypted.hex()
    if not encrypted_hex.startswith("04"):
        encrypted_hex = f"04{encrypted_hex}"
    return encrypted_hex


def _body(msg) -> str:
    try:
        return msg.get_text(strict=False)
    except Exception:
        raw = msg.raw_content or b""
        return f"<binary {len(raw)} bytes>"


def _extract_items(resp_body: str):
    try:
        data = json.loads(resp_body)
    except (json.JSONDecodeError, TypeError):
        return None
    items = data.get("items") if isinstance(data, dict) else None
    if not items or not isinstance(items, list):
        return None
    result = []
    for item in items:
        text_obj = item.get("text") if isinstance(item, dict) else None
        text_content = text_obj.get("content") if isinstance(text_obj, dict) else None
        msg_id = item.get("msgid") if isinstance(item, dict) else None
        result.append({"text": text_content, "msgId": msg_id})
    return result


def _forward_async(payload: dict):
    def _do():
        try:
            body = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            req = Request(FORWARD_URL, data=body, method="POST")
            req.add_header("Content-Type", "application/json")
            sign = _create_rpa_sign()
            if sign:
                req.add_header("X-RPA-SIGN", sign)
            urlopen(req, timeout=10)
        except Exception as e:
            _emit({"ts": time.time(), "error": "forward_failed", "detail": str(e)})

    threading.Thread(target=_do, daemon=True).start()


def response(flow: http.HTTPFlow) -> None:
    if flow.request.method != "POST":
        return
    if not flow.request.pretty_url.startswith(TARGET_URL):
        return

    parsed = urlparse(flow.request.pretty_url)
    qs = parse_qs(parsed.query)
    req_id = qs.get("id", [None])[0]
    resp_text = _body(flow.response)

    # ── 输出到 stdout ──
    items = _extract_items(resp_text)
    rec = {
        "ts": time.time(),
        "id": req_id,
        "url": flow.request.pretty_url,
        "status": flow.response.status_code,
        "items": items,
    }
    _emit(rec)

    # ── 转发 ──
    if items is not None:
        _forward_async(items)


def done():
    """mitmproxy 退出时发送关闭信号。"""
    _emit({"ts": time.time(), "status": "shutdown", "detail": "mitmproxy exiting"})
