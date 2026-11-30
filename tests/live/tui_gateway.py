"""面向 ZhuYe-CLI TUI 演练的本地假 LLM 网关适配器。

只读复用 submodule `zhuye-agent/tests/functional/gateway.py` 的
`ScriptedGateway`，在不修改 submodule 的前提下补齐 TUI 场景所需的扩展：

- `response_delay` / 条目级 `delay_secs`：为 `Esc` 流式中断等时序敏感场景
  制造可控的 busy 窗口，且 `close()` 时可即时唤醒不拖慢收尾；
- 优雅吸收客户端主动断连（`BrokenPipeError` / `ConnectionResetError`），
  避免 TUI 中断回合取消 HTTP 请求后在后台线程打印噪音异常；
- `intercept` 钩子与 `make_aux_router` 工厂：在主脚本队列非空时也能按请求
  特征旁路应答 LLM 摘要压缩（`<summary>`）或 Goal 校验器（`verdict`）调用，
  防止辅助模型调用误吃主流程脚本行。
"""

from __future__ import annotations

import importlib.util
import json
import sys
import threading
from http.server import BaseHTTPRequestHandler
from pathlib import Path
from typing import Any, Callable

REPO_ROOT = Path(__file__).resolve().parents[2]
_SUBMODULE_GATEWAY_PATH = REPO_ROOT / "zhuye-agent" / "tests" / "functional" / "gateway.py"


def _load_submodule_gateway():
    """按精确文件路径加载 submodule 网关模块，避免 sys.path 名称碰撞。"""
    if not _SUBMODULE_GATEWAY_PATH.is_file():
        raise FileNotFoundError(
            f"未找到 submodule 网关文件：{_SUBMODULE_GATEWAY_PATH}（请确认已初始化 zhuye-agent submodule）"
        )
    mod_name = "_zhuye_agent_scripted_gateway"
    cached = sys.modules.get(mod_name)
    if cached is not None:
        return cached
    spec = importlib.util.spec_from_file_location(mod_name, _SUBMODULE_GATEWAY_PATH)
    if spec is None or spec.loader is None:
        raise ImportError(f"无法构造网关模块 spec：{_SUBMODULE_GATEWAY_PATH}")
    mod = importlib.util.module_from_spec(spec)
    sys.modules[mod_name] = mod
    spec.loader.exec_module(mod)
    return mod


_gw_mod = _load_submodule_gateway()
ScriptedGateway = _gw_mod.ScriptedGateway
DEFAULT_GATEWAY_REPLY = _gw_mod.DEFAULT_GATEWAY_REPLY
load_script = _gw_mod.load_script


class TuiScriptedGateway(ScriptedGateway):
    """继承 submodule `ScriptedGateway`，增加响应延迟控制、断连容忍与辅助请求拦截。"""

    def __init__(
        self,
        dialect: str = "openai",
        script: list[dict[str, Any]] | None = None,
        port: int = 0,
        usage: dict[str, int] | None = None,
        router: Callable[[dict[str, Any], int], list[dict[str, Any]] | None] | None = None,
        *,
        response_delay: float = 0.0,
        intercept: Callable[[dict[str, Any], int], dict[str, Any] | None] | None = None,
    ) -> None:
        self.response_delay = float(response_delay)
        self.intercept = intercept
        self._stop_event = threading.Event()
        super().__init__(
            dialect=dialect,
            script=script,
            port=port,
            usage=usage,
            router=router,
        )

    def close(self) -> None:
        """先唤醒可能在等待延迟的响应线程，再关闭 HTTP 服务。"""
        self._stop_event.set()
        super().close()

    def _handle_post(self, handler: BaseHTTPRequestHandler) -> None:
        length = int(handler.headers.get("Content-Length") or 0)
        body = handler.rfile.read(length)
        try:
            parsed = json.loads(body) if body else {}
        except json.JSONDecodeError:
            parsed = {}

        with self._lock:
            self.requests.append(parsed)
            self.request_meta.append(
                {
                    "path": handler.path,
                    "authorization": handler.headers.get("authorization"),
                    "x_api_key": handler.headers.get("x-api-key"),
                    "x_goog_api_key": handler.headers.get("x-goog-api-key"),
                }
            )
            req_no = len(self.requests)
            intercepted = self.intercept(parsed, req_no) if self.intercept is not None else None
            if intercepted is not None:
                entry = self._normalize(intercepted)
            else:
                if self.router is not None and self._repeating is None and not self._queue:
                    routed = self.router(parsed, req_no)
                    if routed is not None:
                        self._queue = [self._normalize(e) for e in routed]
                entry = self._next_entry()

        if entry is None:
            entry = {"type": "text", "text": DEFAULT_GATEWAY_REPLY}

        delay = float(entry.get("delay_secs") or self.response_delay or 0.0)
        if delay > 0:
            # 用可取消事件等待，避免 TUI 中断或用例收尾时卡住网关关闭。
            if self._stop_event.wait(delay):
                return

        status, content_type, payload, extra_headers = self._render(entry, parsed, req_no)
        try:
            handler.send_response(status)
            handler.send_header("Content-Type", content_type)
            for key, value in extra_headers:
                handler.send_header(key, value)
            handler.send_header("Content-Length", str(len(payload)))
            handler.end_headers()
            handler.wfile.write(payload)
        except (BrokenPipeError, ConnectionResetError, OSError):
            # Esc / Ctrl+C 中断流式请求时客户端会直接断开连接，属预期行为。
            pass


def is_summarizer_request(request: dict[str, Any]) -> bool:
    """判断请求是否来自 `zhuye-compact` 的 LLM 摘要器。"""
    blob = json.dumps(request, ensure_ascii=False)
    return (
        "你是一个专业的对话摘要助手" in blob
        or "<previous-summary>" in blob
        or "包裹在 <summary>...</summary> 标签中" in blob
    )


def is_goal_verifier_request(request: dict[str, Any]) -> bool:
    """判断请求是否来自 `zhuye-goal` 的目标完成度校验器。"""
    blob = json.dumps(request, ensure_ascii=False)
    return (
        "strict goal-completion verifier" in blob
        or ("<goal>" in blob and "<latest_work>" in blob)
    )


def make_aux_intercept(
    *,
    summary_text: str = "# 1. 主要请求和意图\n已完成上下文压缩摘要。\n# 9. 可选的下一步\n继续当前任务。",
    goal_verdict: dict[str, Any] | None = None,
    custom: Callable[[dict[str, Any], int], dict[str, Any] | None] | None = None,
) -> Callable[[dict[str, Any], int], dict[str, Any] | None]:
    """构造辅助请求旁路拦截器：优先匹配摘要 / Goal 校验 / 自定义回调。"""
    verdict_obj = goal_verdict or {"verdict": "met", "evidence": ["目标产物与回执已核验"]}
    verdict_json = json.dumps(verdict_obj, ensure_ascii=False)

    def _intercept(request: dict[str, Any], req_no: int) -> dict[str, Any] | None:
        if custom is not None:
            hit = custom(request, req_no)
            if hit is not None:
                return hit
        if is_summarizer_request(request):
            return {"type": "text", "text": f"<summary>\n{summary_text}\n</summary>"}
        if is_goal_verifier_request(request):
            return {"type": "text", "text": verdict_json}
        return None

    return _intercept
