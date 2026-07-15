<script setup lang="ts">
import { ref, onMounted, onUnmounted } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

// 状态
const status = ref<"idle" | "starting" | "running" | "error">("idle");
const statusMessage = ref("");
const messages = ref<Array<{ ts: number; text: string; msgId: string; type: "message" | "error" }>>([]);
const proxyPort = ref(0);
const MAX_MESSAGES = 1000;

// 事件监听器
let unlistenMessage: UnlistenFn | null = null;
let unlistenError: UnlistenFn | null = null;
let unlistenStatus: UnlistenFn | null = null;

// 启动捕获
async function startCapture() {
  status.value = "starting";
  statusMessage.value = "正在启动代理...";

  try {
    const port = await invoke<number>("start_capture");
    proxyPort.value = port;
    status.value = "running";
    statusMessage.value = `代理运行中 (端口: ${port})`;
  } catch (e) {
    status.value = "error";
    statusMessage.value = `启动失败: ${e}`;
  }
}

// 停止捕获
async function stopCapture() {
  try {
    await invoke("stop_capture");
    status.value = "idle";
    statusMessage.value = "";
    proxyPort.value = 0;
  } catch (e) {
    statusMessage.value = `停止失败: ${e}`;
  }
}

// 清空消息
function clearMessages() {
  messages.value = [];
}

onMounted(async () => {
  // 监听捕获消息（包括正常消息和转发错误）
  unlistenMessage = await listen<{
    ts: number;
    items?: Array<{ text?: string; msgId?: string }>;
    error?: string;
    detail?: string;
  }>("capture-message", (event) => {
    const msg = event.payload;

    // 正常消息
    if (msg.items) {
      for (const item of msg.items) {
        if (item.text) {
          messages.value.push({
            ts: msg.ts,
            text: item.text,
            msgId: item.msgId || "",
            type: "message",
          });
        }
      }
    }

    // 转发错误（capture.py 发出的）
    if (msg.error) {
      messages.value.push({
        ts: msg.ts,
        text: `⚠ ${msg.error}: ${msg.detail || "未知错误"}`,
        msgId: "",
        type: "error",
      });
    }

    // 限制消息数量
    if (messages.value.length > MAX_MESSAGES) {
      messages.value = messages.value.slice(-MAX_MESSAGES);
    }
  });

  // 监听错误
  unlistenError = await listen<{ error?: string; detail?: string }>(
    "capture-error",
    (event) => {
      const err = event.payload;
      status.value = "error";
      statusMessage.value = err.detail || err.error || "未知错误";
    }
  );

  // 监听状态变化
  unlistenStatus = await listen<{ mitmdump?: string; chrome?: string; proxy_port?: number; message?: string }>(
    "capture-status",
    (event) => {
      const s = event.payload;
      if (s.message) {
        statusMessage.value = s.message;
      } else if (s.mitmdump === "running" && s.chrome === "running") {
        status.value = "running";
        proxyPort.value = s.proxy_port || 0;
        statusMessage.value = `代理运行中，Chrome 已打开 (端口: ${s.proxy_port})`;
      } else if (s.mitmdump === "running" && s.chrome === "not_found") {
        status.value = "running";
        proxyPort.value = s.proxy_port || 0;
        statusMessage.value = `代理运行中，未找到 Chrome (端口: ${s.proxy_port})`;
      } else if (s.mitmdump === "stopped") {
        status.value = "idle";
        statusMessage.value = "捕获已停止（Chrome 保持打开）";
      } else if (s.chrome === "stopped") {
        statusMessage.value = "Chrome 已关闭，代理仍在运行";
      }
    }
  );
});

onUnmounted(() => {
  unlistenMessage?.();
  unlistenError?.();
  unlistenStatus?.();
});
</script>

<template>
  <div class="container">
    <header>
      <h1>企业微信消息捕获</h1>
      <div class="status-bar">
        <span :class="['status-dot', status]"></span>
        <span class="status-text">{{ statusMessage || "就绪" }}</span>
      </div>
    </header>

    <main>
      <div class="controls">
        <button
          v-if="status === 'idle' || status === 'error'"
          @click="startCapture"
          class="btn btn-primary"
        >
          开始捕获
        </button>
        <button
          v-if="status === 'running'"
          @click="stopCapture"
          class="btn btn-danger"
        >
          停止捕获
        </button>
        <button
          @click="clearMessages"
          class="btn btn-secondary"
          :disabled="messages.length === 0"
        >
          清空消息 ({{ messages.length }})
        </button>
      </div>

      <div class="message-list">
        <div v-if="messages.length === 0" class="empty-state">
          <p>暂无消息</p>
          <p class="hint">
            点击"开始捕获"后，企业微信消息将实时显示在这里
          </p>
        </div>
        <div
          v-for="(msg, i) in messages"
          :key="i"
          :class="['message-item', msg.type]"
        >
          <span class="msg-time">{{
            new Date(msg.ts * 1000).toLocaleTimeString()
          }}</span>
          <span class="msg-text">{{ msg.text }}</span>
        </div>
      </div>
    </main>
  </div>
</template>

<style>
* {
  margin: 0;
  padding: 0;
  box-sizing: border-box;
}

body {
  font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
  background: #f5f5f5;
  color: #333;
}

.container {
  max-width: 800px;
  margin: 0 auto;
  padding: 20px;
}

header {
  margin-bottom: 20px;
}

h1 {
  font-size: 24px;
  margin-bottom: 8px;
}

.status-bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 8px 12px;
  background: white;
  border-radius: 8px;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.1);
}

.status-dot {
  width: 10px;
  height: 10px;
  border-radius: 50%;
  background: #ccc;
}

.status-dot.running {
  background: #4caf50;
}

.status-dot.starting {
  background: #ff9800;
  animation: pulse 1s infinite;
}

.status-dot.error {
  background: #f44336;
}

@keyframes pulse {
  0%,
  100% {
    opacity: 1;
  }
  50% {
    opacity: 0.5;
  }
}

.controls {
  display: flex;
  gap: 8px;
  margin-bottom: 16px;
}

.btn {
  padding: 8px 16px;
  border: none;
  border-radius: 6px;
  cursor: pointer;
  font-size: 14px;
}

.btn-primary {
  background: #1976d2;
  color: white;
}

.btn-danger {
  background: #d32f2f;
  color: white;
}

.btn-secondary {
  background: #e0e0e0;
  color: #333;
}

.btn:disabled {
  opacity: 0.5;
  cursor: not-allowed;
}

.message-list {
  background: white;
  border-radius: 8px;
  box-shadow: 0 1px 3px rgba(0, 0, 0, 0.1);
  min-height: 400px;
  max-height: 600px;
  overflow-y: auto;
}

.empty-state {
  padding: 40px;
  text-align: center;
  color: #999;
}

.hint {
  font-size: 13px;
  margin-top: 8px;
}

.message-item {
  padding: 10px 16px;
  border-bottom: 1px solid #f0f0f0;
  display: flex;
  gap: 12px;
}

.msg-time {
  color: #999;
  font-size: 12px;
  white-space: nowrap;
}

.msg-text {
  flex: 1;
}

.message-item.error {
  background: #fff3e0;
  border-left: 3px solid #ff9800;
}

.message-item.error .msg-text {
  color: #e65100;
  font-size: 13px;
}
</style>
