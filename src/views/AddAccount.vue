<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import {
  api,
  errorMessage,
  type Account,
  type AuthProgress,
  type StartAuth,
} from "../api";

const props = defineProps<{
  initial?: StartAuth | null;
  expectedUid?: string | null;
  provider?: string;
  allowCodeArts?: boolean;
}>();

const selected = ref(props.provider ?? "");
const provider = computed(() => selected.value || "workbuddy");
const providerLabel = computed(() =>
  provider.value === "codearts" ? "CodeArts" : "WorkBuddy",
);
const isCodeArts = computed(() => provider.value === "codearts");
const loginHint = computed(() =>
  isCodeArts.value
    ? "会在浏览器里打开华为云登录页（手机号 + 验证码或扫码）；登录完成后浏览器会回到华为云页面，App 自动继续。"
    : "在浏览器里登录你的 WorkBuddy 账号，完成后这里会自动继续。",
);
const openLabel = computed(() => "打开浏览器");
const waitingLabel = computed(() =>
  isCodeArts.value ? "等待华为云登录…" : "等待浏览器登录…",
);
const emit = defineEmits<{
  (e: "close"): void;
  (e: "done", account: Account, resumed: boolean): void;
}>();

const start = ref<StartAuth | null>(props.initial ?? null);
const phase = ref<"choosing" | "starting" | "waiting" | "done" | "expired" | "error">(
  "starting",
);
const account = ref<Account | null>(null);
const error = ref("");
const note = ref("");
const polls = ref(0);
const now = ref(Date.now());
const busy = ref(false);
const copied = ref(false);
const urlInput = ref<HTMLInputElement | null>(null);

const resumed = computed(() => start.value?.resumed ?? false);
const remainingMs = computed(() => {
  if (!start.value) return 0;
  return Math.max(0, start.value.created_at + 10 * 60 * 1000 - now.value);
});
const remainingText = computed(() => {
  const total = Math.ceil(remainingMs.value / 1000);
  const m = Math.floor(total / 60);
  const s = total % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
});

let pollTimer: number | undefined;
let clockTimer: number | undefined;
let closeTimer: number | undefined;
let copiedTimer: number | undefined;

onMounted(() => {
  clockTimer = window.setInterval(() => {
    now.value = Date.now();
  }, 1000);
  if (start.value) {
    phase.value = "waiting";
    beginPolling();
  } else if (selected.value) {
    void begin();
  } else {
    phase.value = "choosing";
  }
});

onBeforeUnmount(() => {
  stopTimers();
});

function stopTimers() {
  if (pollTimer !== undefined) window.clearInterval(pollTimer);
  if (clockTimer !== undefined) window.clearInterval(clockTimer);
  if (closeTimer !== undefined) window.clearTimeout(closeTimer);
  if (copiedTimer !== undefined) window.clearTimeout(copiedTimer);
  pollTimer = clockTimer = closeTimer = copiedTimer = undefined;
}

function choose(value: string) {
  selected.value = value;
  void begin();
}

async function begin() {
  phase.value = "starting";
  error.value = "";
  try {
    const s = await api.beginAddAccount(props.expectedUid ?? null, provider.value);
    start.value = s;
    now.value = Date.now();
    phase.value = "waiting";
    beginPolling();
  } catch (err) {
    phase.value = "error";
    error.value = errorMessage(err);
  }
}

function beginPolling() {
  if (pollTimer !== undefined) window.clearInterval(pollTimer);
  void pollOnce();
  pollTimer = window.setInterval(() => void pollOnce(), 2000);
}

async function pollOnce() {
  if (busy.value || phase.value !== "waiting") return;
  if (remainingMs.value <= 0) {
    phase.value = "expired";
    error.value = "授权会话已超过 10 分钟，请重新发起。";
    stopPolling();
    return;
  }
  busy.value = true;
  try {
    const res: AuthProgress = await api.pollAddAccount(provider.value);
    if (phase.value !== "waiting") return;
    polls.value += 1;
    if (res.status === "pending") {
      note.value = res.code ? `服务端等待登录（code ${res.code}）` : "服务端等待登录";
    } else if (res.status === "done") {
      account.value = res.account;
      phase.value = "done";
      stopTimers();
      clockTimer = window.setInterval(() => (now.value = Date.now()), 1000);
      closeTimer = window.setTimeout(() => {
        emit("done", res.account, resumed.value);
      }, 1000);
    } else if (res.status === "expired") {
      phase.value = "expired";
      error.value = "授权会话已超时（10 分钟），请重新发起。";
      stopPolling();
    } else if (res.status === "failed") {
      phase.value = "error";
      error.value = `服务端返回 HTTP ${res.http_status}：${res.message}`;
      stopPolling();
    } else if (res.status === "idle") {
      phase.value = "expired";
      error.value = "授权会话已失效，请重新发起。";
      stopPolling();
    }
  } catch (err) {
    // 网络抖动不结束会话：继续轮询，只把错误显示在旁边。
    note.value = `网络波动，正在重试：${errorMessage(err)}`;
  } finally {
    busy.value = false;
  }
}

function stopPolling() {
  if (pollTimer !== undefined) window.clearInterval(pollTimer);
  pollTimer = undefined;
}

async function openBrowser() {
  try {
    await api.openPendingAuth(provider.value);
  } catch (err) {
    note.value = errorMessage(err);
  }
}

async function copyUrl() {
  if (!start.value) return;
  try {
    await navigator.clipboard.writeText(start.value.auth_url);
    copied.value = true;
    copiedTimer = window.setTimeout(() => (copied.value = false), 1600);
  } catch {
    urlInput.value?.select();
    note.value = "自动复制失败，已选中链接，请按 ⌘C。";
  }
}

async function restart() {
  stopTimers();
  try {
    await api.cancelAddAccount(provider.value);
  } catch {
    // 忽略：下面会重新申请。
  }
  start.value = null;
  polls.value = 0;
  note.value = "";
  now.value = Date.now();
  clockTimer = window.setInterval(() => (now.value = Date.now()), 1000);
  await begin();
}

async function close() {
  stopTimers();
  // 已拿到凭证但成功提示还没播完就关了：照样通知父组件刷新列表。
  if (phase.value === "done" && account.value) {
    emit("done", account.value, resumed.value);
    return;
  }
  if (phase.value === "waiting" || phase.value === "starting") {
    try {
      await api.cancelAddAccount(provider.value);
    } catch {
      // 不影响关闭。
    }
  }
  emit("close");
}
</script>

<template>
  <div class="backdrop" @click.self="close">
    <section class="dialog" role="dialog" aria-modal="true" aria-labelledby="add-title">
      <header class="head">
        <div>
          <h2 id="add-title">
            {{
              resumed
                ? "继续授权"
                : phase === "choosing"
                  ? "添加账号"
                  : `添加 ${providerLabel} 账号`
            }}
          </h2>
          <p class="sub">登录凭证只保存在本机</p>
        </div>
        <button class="icon" title="关闭" @click="close">✕</button>
      </header>

      <div v-if="phase === 'choosing'" class="choose">
        <button class="choose-card" @click="choose('workbuddy')">
          <strong>WorkBuddy</strong>
          <span>浏览器授权，签到积分</span>
        </button>
        <button
          v-if="props.allowCodeArts !== false"
          class="choose-card"
          @click="choose('codearts')"
        >
          <strong>CodeArts</strong>
          <span>华为云账号，活动福利签到</span>
        </button>
      </div>

      <div v-else-if="phase === 'starting'" class="starting">
        <span class="spinner" aria-hidden="true"></span>
        <span>正在申请授权链接…</span>
      </div>

      <template v-else-if="phase === 'done' && account">
        <div class="done">
          <span class="check">✓</span>
          <div>
            <strong>{{ account.nickname || "账号" }} 已添加</strong>
            <p>{{ providerLabel }} · 凭证已保存到本机</p>
          </div>
        </div>
      </template>

      <template v-else-if="start">
        <p class="lead">
          {{ loginHint }}
          <strong v-if="!isCodeArts">
            如果浏览器已登录其他账号，请用无痕窗口打开。
          </strong>
        </p>

        <label class="label" for="auth-url">授权链接</label>
        <div class="url-row">
          <input
            id="auth-url"
            ref="urlInput"
            class="url"
            readonly
            :value="start.auth_url"
            @focus="($event.target as HTMLInputElement).select()"
          />
          <button class="ghost" @click="copyUrl">{{ copied ? "已复制" : "复制" }}</button>
          <button class="ghost" @click="openBrowser">{{ openLabel }}</button>
        </div>

        <div v-if="phase === 'waiting'" class="wait">
          <span class="spinner small" aria-hidden="true"></span>
          <div>
            <strong>{{ waitingLabel }}</strong>
            <p>
              剩余 {{ remainingText }} · 已轮询 {{ polls }} 次
              <span v-if="note"> · {{ note }}</span>
            </p>
          </div>
        </div>

        <div v-else-if="phase === 'expired'" class="notice warn">
          {{ error }}
          <button class="link" @click="restart">重新发起</button>
        </div>

        <div v-else-if="phase === 'error'" class="notice bad">
          {{ error }}
          <button class="link" @click="restart">重试</button>
        </div>
      </template>

      <template v-else>
        <div class="notice bad">
          {{ error || "无法发起授权" }}
          <button class="link" @click="restart">重试</button>
        </div>
      </template>

      <footer class="foot">
        <span class="hint">
          链接 10 分钟内有效；同一账号重复添加不会产生副本。
        </span>
        <button class="ghost" @click="close">{{ phase === "done" ? "关闭" : "取消" }}</button>
      </footer>
    </section>
  </div>
</template>

<style scoped>
.backdrop {
  position: fixed;
  inset: 0;
  background: rgba(9, 12, 20, 0.42);
  backdrop-filter: blur(3px);
  display: grid;
  place-items: center;
  padding: 24px;
  z-index: 50;
  animation: fade 0.14s ease-out;
}

.dialog {
  width: min(560px, 100%);
  background: var(--panel);
  color: var(--text);
  border: 1px solid var(--line);
  border-radius: 16px;
  box-shadow: 0 24px 64px rgba(0, 0, 0, 0.26);
  padding: 22px 22px 16px;
  animation: rise 0.18s ease-out;
}

.head {
  display: flex;
  justify-content: space-between;
  gap: 12px;
  align-items: flex-start;
}

h2 {
  margin: 0;
  font-size: 19px;
  letter-spacing: -0.01em;
}

.sub {
  margin: 4px 0 0;
  font-size: 12.5px;
  color: var(--muted);
}

.icon {
  border: 0;
  background: transparent;
  color: var(--muted);
  font-size: 15px;
  padding: 4px 6px;
  border-radius: 8px;
  cursor: pointer;
}

.icon:hover {
  background: var(--hover);
  color: var(--text);
}

.starting {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 40px 4px;
  color: var(--muted);
  font-size: 14px;
}

.lead {
  margin: 16px 0 14px;
  font-size: 13.5px;
  line-height: 1.55;
  color: var(--text-2);
}

.lead strong {
  color: var(--text);
  font-weight: 600;
}

.label {
  display: block;
  font-size: 12px;
  color: var(--muted);
  margin-bottom: 6px;
}

.url-row {
  display: flex;
  gap: 6px;
}

.url {
  flex: 1;
  min-width: 0;
  font-size: 12px;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  padding: 9px 10px;
  border-radius: 9px;
  border: 1px solid var(--line);
  background: var(--input);
  color: var(--text-2);
}

.ghost {
  border: 1px solid var(--line);
  background: var(--input);
  color: var(--text);
  padding: 8px 12px;
  border-radius: 9px;
  font-size: 12.5px;
  cursor: pointer;
  white-space: nowrap;
}

.ghost:hover {
  background: var(--hover);
}

.wait {
  margin-top: 16px;
  display: flex;
  gap: 12px;
  align-items: flex-start;
  padding: 14px;
  border-radius: 12px;
  background: var(--soft);
  border: 1px solid var(--line);
}

.wait strong {
  font-size: 13.5px;
}

.wait p {
  margin: 3px 0 0;
  font-size: 12px;
  color: var(--muted);
  line-height: 1.5;
}

.notice {
  margin-top: 16px;
  padding: 12px 14px;
  border-radius: 10px;
  font-size: 13px;
  line-height: 1.5;
}

.notice.warn {
  background: rgba(245, 165, 36, 0.12);
  border: 1px solid rgba(245, 165, 36, 0.3);
}

.notice.bad {
  background: rgba(229, 72, 77, 0.1);
  border: 1px solid rgba(229, 72, 77, 0.28);
}

.link {
  border: 0;
  background: transparent;
  color: var(--accent);
  cursor: pointer;
  font-size: 13px;
  padding: 0;
  margin-left: 6px;
  text-decoration: underline;
}

.done {
  display: flex;
  align-items: center;
  gap: 14px;
  padding: 26px 4px;
}

.check {
  width: 38px;
  height: 38px;
  border-radius: 50%;
  display: grid;
  place-items: center;
  background: rgba(46, 160, 67, 0.14);
  color: #2ea043;
  font-size: 19px;
}

.done p {
  margin: 3px 0 0;
  color: var(--muted);
  font-size: 12.5px;
}

.foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: 20px;
  padding-top: 14px;
  border-top: 1px solid var(--line);
}

.choose {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 12px;
  padding: 8px 0;
}

.choose-card {
  display: flex;
  flex-direction: column;
  gap: 6px;
  align-items: flex-start;
  padding: 18px;
  border: 1px solid var(--line);
  border-radius: 10px;
  background: var(--surface);
  color: var(--text);
  text-align: left;
  cursor: pointer;
}

.choose-card:hover {
  border-color: var(--brand);
  background: var(--surface-2);
}

.choose-card strong {
  font-size: 15px;
}

.choose-card span {
  font-size: 12px;
  color: var(--muted);
}

.hint {
  font-size: 11.5px;
  color: var(--muted);
}

.spinner {
  width: 18px;
  height: 18px;
  border-radius: 50%;
  border: 2px solid var(--line);
  border-top-color: var(--accent);
  animation: spin 0.8s linear infinite;
  flex: none;
}

.spinner.small {
  width: 14px;
  height: 14px;
  margin-top: 2px;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}

@keyframes fade {
  from {
    opacity: 0;
  }
}

@keyframes rise {
  from {
    opacity: 0;
    transform: translateY(6px);
  }
}

@media (max-width: 720px) {
  .backdrop {
    padding: 0;
    background: var(--panel);
  }

  .dialog {
    width: 100%;
    min-height: 100%;
    border: 0;
    border-radius: 0;
    box-shadow: none;
    padding: 26px 18px 20px;
  }
}
</style>
