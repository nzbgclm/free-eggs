<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import workbuddyIcon from "../assets/workbuddy.png";
import codeartsIcon from "../assets/codearts.png";
import doubaoIcon from "../assets/doubao.png";
import raccoonIcon from "../assets/raccoon.png";
import {
  api,
  errorMessage,
  type Account,
  type AuthProgress,
  type StartAuth,
} from "../api";

const props = withDefaults(
  defineProps<{
    initial?: StartAuth | null;
    expectedUid?: string | null;
    provider?: string;
    allowCodeArts?: boolean;
    ios?: boolean;
  }>(),
  { allowCodeArts: true },
);

const selected = ref(props.provider ?? "");
const provider = computed(() => selected.value || "workbuddy");
const providerLabel = computed(() => {
  if (provider.value === "codearts") return "CodeArts";
  if (provider.value === "doubao") return "豆包";
  if (provider.value === "raccoon") return "商汤小浣熊";
  return "WorkBuddy";
});
const isCodeArts = computed(() => provider.value === "codearts");
const loginHint = computed(() =>
  isCodeArts.value
    ? "会在浏览器里打开华为云登录页（手机号 + 验证码或扫码）；桌面端登录完成后 App 自动继续，iPhone 上回来点「已登录，继续」即可。"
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
const phase = ref<
  | "choosing"
  | "starting"
  | "waiting"
  | "doubao"
  | "cookie"
  | "raccoon"
  | "done"
  | "expired"
  | "error"
>("starting");
const cookieText = ref("");
const raccoonToken = ref("");
const raccoonBusy = ref(false);
const cookieBusy = ref(false);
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

let unlisteners: UnlistenFn[] = [];

onMounted(() => {
  void setupDoubaoListeners();
  void setupRaccoonListeners();
  clockTimer = window.setInterval(() => {
    now.value = Date.now();
  }, 1000);
  if (start.value) {
    phase.value = "waiting";
    beginPolling();
  } else if (selected.value === "doubao") {
    if (props.ios) phase.value = "cookie";
    else void startDoubaoLogin();
  } else if (selected.value === "raccoon") {
    if (props.ios) phase.value = "raccoon";
    else void startRaccoonLogin();
  } else if (selected.value) {
    void begin();
  } else {
    phase.value = "choosing";
  }
});

onBeforeUnmount(() => {
  stopTimers();
  for (const release of unlisteners) release();
  unlisteners = [];
  if (phase.value === "doubao") void api.closeDoubaoLogin().catch(() => {});
  if (phase.value === "raccoon") void api.closeRaccoonLogin().catch(() => {});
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
  error.value = "";
  if (value === "doubao") {
    if (props.ios) {
      phase.value = "cookie";
      return;
    }
    void startDoubaoLogin();
    return;
  }
  if (value === "raccoon") {
    raccoonToken.value = "";
    if (props.ios) {
      phase.value = "raccoon";
      return;
    }
    void startRaccoonLogin();
    return;
  }
  void begin();
}

async function setupRaccoonListeners() {
  unlisteners.push(
    await listen<Account>("raccoon-added", (event) => {
      account.value = event.payload;
      phase.value = "done";
      window.setTimeout(() => emit("done", event.payload, false), 700);
    }),
  );
  unlisteners.push(
    await listen<string>("raccoon-login-failed", (event) => {
      if (phase.value !== "raccoon") return;
      error.value = event.payload || "登录失败，请重试";
    }),
  );
}

async function setupDoubaoListeners() {
  unlisteners.push(
    await listen<Account>("doubao-added", (event) => {
      account.value = event.payload;
      phase.value = "done";
      stopTimers();
      window.setTimeout(() => emit("done", event.payload, false), 800);
    }),
  );
  unlisteners.push(
    await listen<string>("doubao-login-failed", (event) => {
      if (phase.value !== "doubao") return;
      error.value = event.payload || "豆包登录未完成";
    }),
  );
}

async function startDoubaoLogin() {
  if (props.ios) {
    phase.value = "cookie";
    return;
  }
  phase.value = "doubao";
  error.value = "";
  try {
    await api.openDoubaoLogin();
  } catch (err) {
    error.value = errorMessage(err);
  }
}

async function cancelDoubao() {
  try {
    await api.closeDoubaoLogin();
  } catch {
    // 窗口可能已经关了。
  }
  phase.value = "choosing";
  selected.value = "";
  error.value = "";
}

async function addDoubao() {
  const cookie = cookieText.value.trim();
  if (!cookie || cookieBusy.value) return;
  cookieBusy.value = true;
  error.value = "";
  try {
    const view = await api.addDoubaoAccount(cookie);
    account.value = view;
    phase.value = "done";
    window.setTimeout(() => emit("done", view, false), 700);
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    cookieBusy.value = false;
  }
}

async function startRaccoonLogin() {
  phase.value = "raccoon";
  error.value = "";
  try {
    await api.openRaccoonLogin();
  } catch (err) {
    error.value = errorMessage(err);
  }
}

async function cancelRaccoon() {
  await api.closeRaccoonLogin().catch(() => {});
  phase.value = "choosing";
  selected.value = "";
  error.value = "";
}

async function addRaccoon() {
  const token = raccoonToken.value.trim();
  if (!token || raccoonBusy.value) return;
  raccoonBusy.value = true;
  error.value = "";
  try {
    const view = await api.addRaccoonAccount(token);
    account.value = view;
    phase.value = "done";
    window.setTimeout(() => emit("done", view, false), 700);
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    raccoonBusy.value = false;
  }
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
    if (props.ios && isCodeArts.value) {
      // iOS 不能把用户丢到 Safari：本地回调端口在后台会被挂起。
      void api.openCodeArtsLogin(s.auth_url).catch((err) => {
        note.value = errorMessage(err);
      });
    }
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

/** 「已登录，继续」：跳过浏览器回调这一步，立刻确认一次授权结果。 */
const checking = ref(false);

async function checkNow() {
  if (checking.value) return;
  checking.value = true;
  note.value = "正在确认授权，请稍候…";
  try {
    // 浏览器登录完成后服务端可能稍晚才拿到 code，多试几次。
    for (let i = 0; i < 5; i += 1) {
      if (phase.value !== "waiting") break;
      await pollOnce();
      if (phase.value !== "waiting") break;
      await new Promise((resolve) => window.setTimeout(resolve, 1200));
    }
    if (phase.value === "waiting") {
      note.value = "还没收到登录结果，请确认浏览器里已经登录成功。";
    }
  } finally {
    checking.value = false;
  }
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
      if (props.ios && isCodeArts.value) {
        void api.closeCodeArtsLogin().catch(() => {});
      }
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
    if (props.ios && isCodeArts.value && start.value) {
      await api.openCodeArtsLogin(start.value.auth_url);
      return;
    }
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

async function cancelLogin() {
  stopTimers();
  if (phase.value === "waiting" || phase.value === "starting") {
    try {
      await api.cancelAddAccount(provider.value);
    } catch {
      // 忽略：即使后端取消失败，也回到供应商列表。
    }
  }
  if (props.ios && isCodeArts.value) {
    void api.closeCodeArtsLogin().catch(() => {});
  }
  start.value = null;
  selected.value = "";
  polls.value = 0;
  note.value = "";
  error.value = "";
  now.value = Date.now();
  clockTimer = window.setInterval(() => (now.value = Date.now()), 1000);
  phase.value = "choosing";
}

async function back() {
  // 正在登录时，返回只取消当前登录并停留在添加页，不关闭整个页面。
  if (phase.value === "doubao") {
    await cancelDoubao();
    return;
  }
  if (phase.value === "cookie") {
    phase.value = "choosing";
    selected.value = "";
    return;
  }
  if (phase.value === "waiting" || phase.value === "starting" || phase.value === "expired" || phase.value === "error") {
    await cancelLogin();
    return;
  }
  await close();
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
  if (phase.value === "doubao") {
    void api.closeDoubaoLogin().catch(() => {});
  }
  if (props.ios && isCodeArts.value) {
    void api.closeCodeArtsLogin().catch(() => {});
  }
  emit("close");
}
</script>

<template>
  <div class="backdrop" @click.self="back">
    <section class="dialog" role="dialog" aria-modal="true" aria-labelledby="add-title">
      <header class="head">
        <button class="back" title="返回" aria-label="返回" @click="back">
          <svg
            viewBox="0 0 24 24"
            width="20"
            height="20"
            fill="none"
            stroke="currentColor"
            stroke-width="2.2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M15 5l-7 7 7 7" />
          </svg>
        </button>
        <div class="head-titles">
          <h2 id="add-title">添加账号</h2>
          <p class="sub">登录凭证只保存在本机</p>
        </div>
        <span class="head-spacer" aria-hidden="true"></span>
      </header>

      <div v-if="phase === 'choosing'" class="choose">
        <button class="choose-card" @click="choose('workbuddy')">
          <img :src="workbuddyIcon" alt="" class="choose-icon" />
          <span class="choose-text">
            <strong>WorkBuddy</strong>
            <span>浏览器授权，签到积分</span>
          </span>
          <svg
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            class="choose-chevron"
            aria-hidden="true"
          >
            <path d="M9 6l6 6-6 6" />
          </svg>
        </button>
        <button
          v-if="props.allowCodeArts !== false"
          class="choose-card"
          @click="choose('codearts')"
        >
          <img :src="codeartsIcon" alt="" class="choose-icon" />
          <span class="choose-text">
            <strong>CodeArts</strong>
            <span>华为云账号，活动福利签到</span>
          </span>
          <svg
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            class="choose-chevron"
            aria-hidden="true"
          >
            <path d="M9 6l6 6-6 6" />
          </svg>
        </button>
        <button class="choose-card" @click="choose('doubao')">
          <img :src="doubaoIcon" alt="" class="choose-icon" />
          <span class="choose-text">
            <strong>豆包</strong>
            <span>登录豆包，每日签到 200 额度</span>
          </span>
          <svg
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            class="choose-chevron"
            aria-hidden="true"
          >
            <path d="M9 6l6 6-6 6" />
          </svg>
        </button>
        <button class="choose-card" @click="choose('raccoon')">
          <img :src="raccoonIcon" alt="" class="choose-icon" />
          <span class="choose-text">
            <strong>商汤小浣熊</strong>
            <span>粘贴登录令牌，每日登录送积分</span>
          </span>
          <svg
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            class="choose-chevron"
            aria-hidden="true"
          >
            <path d="M9 6l6 6-6 6" />
          </svg>
        </button>
      </div>

      <div v-else-if="phase === 'doubao'" class="cookie">
        <p class="lead">
          已打开豆包登录窗口：在弹窗里登录后会自动读取登录态并添加账号，不需要手动复制
          Cookie。
        </p>
        <div class="wait">
          <span class="spinner small" aria-hidden="true"></span>
          <div>
            <strong>等待豆包登录…</strong>
            <p>如果窗口被关掉，可以重新打开；登录成功后本页会自动完成。</p>
          </div>
        </div>
        <div v-if="error" class="notice bad">{{ error }}</div>
        <div class="cookie-actions">
          <button v-if="!props.ios" class="ghost" @click="phase = 'cookie'">
            改用粘贴 Cookie
          </button>
          <button class="ghost" @click="cancelDoubao">取消</button>
          <button v-if="!props.ios" class="primary" @click="startDoubaoLogin">
            重新打开登录窗口
          </button>
        </div>
      </div>

      <div v-else-if="phase === 'raccoon' && props.ios" class="cookie">
        <p class="lead">
          在电脑上登录 xiaohuanxiong.com，打开开发者工具 → Application → Local
          Storage → 复制其中以 eyJ 开头的 access token 粘贴到这里。iPhone 上无法直接登录小浣熊网页版。
        </p>
        <textarea
          v-model="raccoonToken"
          class="cookie-input"
          rows="5"
          placeholder="粘贴 access token（JWT，形如 eyJhbGciOi...）"
          spellcheck="false"
        ></textarea>
        <p class="url-hint">
          令牌会过期，失效后重新取一次即可；同一账号重复添加不会产生副本。
        </p>
        <div v-if="error" class="notice bad">{{ error }}</div>
        <div class="cookie-actions">
          <button class="ghost" @click="back">返回</button>
          <button
            class="primary"
            :disabled="raccoonBusy || !raccoonToken.trim()"
            @click="addRaccoon"
          >
            {{ raccoonBusy ? "正在验证…" : "验证并添加" }}
          </button>
        </div>
      </div>

      <div v-else-if="phase === 'raccoon'" class="cookie">
        <p class="lead">
          已打开小浣熊登录窗口：在弹窗里登录后会自动读取登录态并添加账号，不需要手动复制令牌。
        </p>
        <div class="wait">
          <span class="spinner small" aria-hidden="true"></span>
          <div>
            <strong>等待小浣熊登录…</strong>
            <p>如果窗口被关掉，可以重新打开；登录成功后本页会自动完成。</p>
          </div>
        </div>
        <div v-if="error" class="notice bad">{{ error }}</div>
        <div class="cookie-actions">
          <button class="ghost" @click="cancelRaccoon">取消</button>
          <button class="primary" @click="startRaccoonLogin">重新打开登录窗口</button>
        </div>
      </div>

      <div v-else-if="phase === 'cookie'" class="cookie">
        <p class="lead">
          <template v-if="props.ios">
            在电脑上登录 doubao.com，打开开发者工具 → Network → 任一 doubao.com
            请求 → 复制请求头里的 Cookie 整段粘贴到这里。iPhone 上无法直接登录豆包网页版。
          </template>
          <template v-else>
            也可以手动粘贴：在浏览器登录 doubao.com 后，复制请求头里的 Cookie；只保存在本机
            0600 文件，不会上传。
          </template>
        </p>
        <textarea
          v-model="cookieText"
          class="cookie-input"
          rows="5"
          placeholder="sessionid=...; sid_tt=...; multi_sids=..."
          spellcheck="false"
        ></textarea>
        <p class="url-hint">
          至少包含 sessionid、sid_tt、multi_sids 三项；Cookie 会过期，失效后重新粘贴即可。
        </p>
        <div v-if="error" class="notice bad">{{ error }}</div>
        <div class="cookie-actions">
          <button class="ghost" @click="back">返回</button>
          <button
            class="primary"
            :disabled="cookieBusy || !cookieText.trim()"
            @click="addDoubao"
          >
            {{ cookieBusy ? "正在验证…" : "验证并添加" }}
          </button>
        </div>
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

        <p class="url-hint">链接 10 分钟内有效；同一账号重复添加不会产生副本。</p>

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

        <div v-if="phase === 'waiting' && props.ios" class="notice info">
          在浏览器里登录完成后回到这里，点下面的「已登录，继续」，不需要再点浏览器里的任何链接。
          <button class="link" :disabled="checking" @click="checkNow">
            {{ checking ? "正在确认…" : "已登录，继续" }}
          </button>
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

      <footer
        v-if="phase !== 'choosing' && phase !== 'cookie' && phase !== 'doubao' && phase !== 'raccoon' && phase !== 'done'"
        class="foot"
      >
        <button class="ghost" @click="cancelLogin">
          {{ phase === "waiting" || phase === "starting" ? "取消登录" : "重新填写" }}
        </button>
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
  display: grid;
  grid-template-columns: 38px minmax(0, 1fr) 38px;
  align-items: center;
  gap: 8px;
}

.head-titles {
  text-align: center;
}

.back {
  display: grid;
  place-items: center;
  width: 38px;
  height: 38px;
  padding: 0;
  border: 1px solid rgba(255, 255, 255, 0.62);
  border-radius: 999px;
  background: rgba(252, 252, 254, 0.55);
  -webkit-backdrop-filter: blur(22px) saturate(180%);
  backdrop-filter: blur(22px) saturate(180%);
  box-shadow:
    0 4px 14px rgba(20, 24, 31, 0.12),
    inset 0 1px 0 rgba(255, 255, 255, 0.6);
  color: var(--text);
  cursor: pointer;
}

@media (prefers-color-scheme: dark) {
  .back {
    border-color: rgba(255, 255, 255, 0.14);
    background: rgba(28, 29, 33, 0.55);
    box-shadow:
      0 4px 14px rgba(0, 0, 0, 0.34),
      inset 0 1px 0 rgba(255, 255, 255, 0.08);
  }
}

h2 {
  margin: 0;
  font-size: 18px;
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

.notice.info {
  background: rgba(37, 99, 235, 0.08);
  border: 1px solid rgba(37, 99, 235, 0.24);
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
  justify-content: flex-end;
  gap: 12px;
  margin-top: 20px;
  padding-top: 14px;
  border-top: 1px solid var(--line);
}

.choose {
  display: grid;
  grid-template-columns: 1fr;
  gap: 10px;
  padding: 12px 0;
}

.choose-card {
  display: flex;
  flex-direction: row;
  gap: 12px;
  align-items: center;
  padding: 14px 15px;
  border: 1px solid var(--line);
  border-radius: 14px;
  background: var(--surface);
  color: var(--text);
  text-align: left;
  cursor: pointer;
}

.choose-card:hover {
  border-color: var(--brand);
  background: var(--surface-2);
}

.choose-icon {
  width: 42px;
  height: 42px;
  border-radius: 11px;
  object-fit: cover;
  flex: none;
}

.choose-text {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  flex: 1;
}

.choose-text strong {
  font-size: 15.5px;
}

.choose-text span {
  font-size: 12px;
  color: var(--muted);
}

.choose-chevron {
  color: var(--muted);
  flex: none;
}

.url-hint {
  margin: 8px 0 0;
  font-size: 11.5px;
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
    padding: calc(env(safe-area-inset-top) + 14px) 18px
      calc(env(safe-area-inset-bottom) + 20px);
  }
}
.cookie-input {
  width: 100%;
  box-sizing: border-box;
  min-height: 120px;
  padding: 10px 12px;
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 12px;
  line-height: 1.5;
  color: var(--text);
  background: var(--surface);
  border: 1px solid var(--line);
  border-radius: 10px;
  resize: vertical;
}

.cookie-actions {
  display: flex;
  justify-content: flex-end;
  gap: 10px;
  margin-top: 14px;
}
</style>
