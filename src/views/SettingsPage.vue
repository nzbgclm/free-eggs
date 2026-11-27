<script setup lang="ts">
import { onMounted, ref } from "vue";
import {
  api,
  errorMessage,
  type ScheduleStatus,
  type SignLogEntry,
} from "../api";
import {
  cancel as cancelNotifications,
  isPermissionGranted,
  pending as pendingNotifications,
  requestPermission,
  sendNotification,
  Schedule,
} from "@tauri-apps/plugin-notification";
import {
  disable as disableAutostart,
  enable as enableAutostart,
  isEnabled as isAutostartEnabled,
} from "@tauri-apps/plugin-autostart";
import { maskAccountIds, setMaskAccountIds } from "../prefs";

type Tab = "general" | "logs" | "about";

const props = defineProps<{ mobile?: boolean }>();
const emit = defineEmits<{ (e: "close"): void }>();

const tab = ref<Tab>("general");
const tabs: { id: Tab; label: string }[] = [
  { id: "general", label: "通用" },
  { id: "logs", label: "签到日志" },
  { id: "about", label: "关于" },
];

const schedule = ref<ScheduleStatus | null>(null);
const autostart = ref(false);
const autostartBusy = ref(false);
const busy = ref(false);
const notice = ref("");

const REMINDER_KEY = "freeeggs.reminderEnabled";
const REMINDER_TIME_KEY = "freeeggs.reminderAt";
const REMINDER_TITLE = "FreeEggs 签到提醒";
const reminderEnabled = ref(localStorage.getItem(REMINDER_KEY) === "1");
const reminderTime = ref(localStorage.getItem(REMINDER_TIME_KEY) ?? "09:00");
const reminderBusy = ref(false);

const logs = ref<SignLogEntry[]>([]);
const logsLoading = ref(false);
const logsError = ref("");

const OUTCOME_LABELS: Record<string, string> = {
  success: "签到成功",
  already: "今日已签",
  inactive: "活动未开放",
  auth_expired: "需重新授权",
  rate_limited: "触发限流",
  network_error: "网络错误",
  failed: "失败",
};

function providerName(provider: string) {
  if (provider === "workbuddy") return "WorkBuddy";
  if (provider === "codearts") return "CodeArts";
  return provider;
}

async function loadSchedule() {
  try {
    schedule.value = await api.scheduleStatus();
  } catch (err) {
    notice.value = errorMessage(err);
  }
}

async function toggleSchedule() {
  if (busy.value) return;
  busy.value = true;
  notice.value = "";
  try {
    schedule.value = schedule.value?.installed
      ? await api.uninstallSchedule()
      : await api.installSchedule();
    notice.value = schedule.value.installed ? "已开启每日自动签到" : "已关闭每日自动签到";
  } catch (err) {
    notice.value = errorMessage(err);
  } finally {
    busy.value = false;
  }
}

async function loadLogs() {
  logsLoading.value = true;
  logsError.value = "";
  try {
    logs.value = await api.listSignLogs(200);
  } catch (err) {
    logsError.value = errorMessage(err);
  } finally {
    logsLoading.value = false;
  }
}

function select(next: Tab) {
  tab.value = next;
  if (next === "logs" && !logsLoading.value) void loadLogs();
}

function logTime(ms: number) {
  return new Date(ms).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
}

async function loadAutostart() {
  if (props.mobile) return;
  try {
    autostart.value = await isAutostartEnabled();
  } catch {
    autostart.value = false;
  }
}

async function toggleAutostart() {
  if (autostartBusy.value) return;
  autostartBusy.value = true;
  notice.value = "";
  try {
    if (autostart.value) {
      await disableAutostart();
    } else {
      await enableAutostart();
    }
    autostart.value = await isAutostartEnabled();
    notice.value = autostart.value ? "已开启开机自动启动" : "已关闭开机自动启动";
  } catch (err) {
    notice.value = errorMessage(err);
  } finally {
    autostartBusy.value = false;
  }
}

onMounted(() => {
  void loadSchedule();
  void loadAutostart();
  void syncReminderPending();
});

function reminderParts() {
  const [hour, minute] = reminderTime.value.split(":").map((part) => Number(part));
  return { hour: Number.isFinite(hour) ? hour : 9, minute: Number.isFinite(minute) ? minute : 0 };
}

async function syncReminderPending() {
  if (!props.mobile) return;
  try {
    const items = await pendingNotifications();
    reminderEnabled.value = items.some((item) => item.title === REMINDER_TITLE);
  } catch {
    // 通知插件不可用时保持本地开关状态。
  }
}

async function cancelReminder() {
  const items = await pendingNotifications();
  const ids = items
    .filter((item) => item.title === REMINDER_TITLE)
    .map((item) => item.id);
  if (ids.length > 0) await cancelNotifications(ids);
}

async function applyReminder() {
  if (!props.mobile) return;
  reminderBusy.value = true;
  try {
    if (!reminderEnabled.value) {
      await cancelReminder();
      localStorage.setItem(REMINDER_KEY, "0");
      notice.value = "已关闭每日签到提醒";
      return;
    }
    const granted =
      (await isPermissionGranted()) || (await requestPermission()) === "granted";
    if (!granted) {
      reminderEnabled.value = false;
      localStorage.setItem(REMINDER_KEY, "0");
      notice.value = "没有通知权限，无法开启提醒";
      return;
    }
    await cancelReminder();
    sendNotification({
      title: REMINDER_TITLE,
      body: "记得打开 FreeEggs 领取今天的签到积分。",
      schedule: Schedule.interval(reminderParts()),
    });
    localStorage.setItem(REMINDER_KEY, "1");
    localStorage.setItem(REMINDER_TIME_KEY, reminderTime.value);
    notice.value = `每天 ${reminderTime.value} 提醒你签到`;
  } catch (err) {
    reminderEnabled.value = false;
    notice.value = errorMessage(err);
  } finally {
    reminderBusy.value = false;
  }
}

function toggleReminder() {
  reminderEnabled.value = !reminderEnabled.value;
  void applyReminder();
}

function onReminderTimeChange(event: Event) {
  const value = (event.target as HTMLInputElement).value;
  if (!/^\d{2}:\d{2}$/.test(value)) return;
  reminderTime.value = value;
  if (reminderEnabled.value) void applyReminder();
}
</script>

<template>
  <div class="settings">
    <aside class="side">
      <div class="side-title">
        <button v-if="props.mobile" class="back" @click="emit('close')">
          ‹ 返回
        </button>
        <span>设置</span>
      </div>
      <nav class="nav">
        <button
          v-for="item in tabs"
          :key="item.id"
          class="nav-item"
          :class="{ active: tab === item.id }"
          @click="select(item.id)"
        >
          <svg
            v-if="item.id === 'general'"
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <circle cx="12" cy="12" r="3" />
            <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
          </svg>
          <svg
            v-else-if="item.id === 'logs'"
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
            <polyline points="14 2 14 8 20 8" />
            <line x1="8" y1="13" x2="16" y2="13" />
            <line x1="8" y1="17" x2="13" y2="17" />
          </svg>
          <svg
            v-else
            viewBox="0 0 24 24"
            width="16"
            height="16"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <circle cx="12" cy="12" r="9" />
            <line x1="12" y1="11" x2="12" y2="16" />
            <line x1="12" y1="8" x2="12.01" y2="8" />
          </svg>
          <span>{{ item.label }}</span>
        </button>
      </nav>
      <div class="side-foot">Free Eggs</div>
    </aside>

    <section class="content">
      <template v-if="tab === 'general'">
        <h1>通用</h1>
        <p class="lead">自动化与运行方式</p>
        <div v-if="!props.mobile" class="card">
          <div class="row">
            <div class="text">
              <strong>开机自动启动</strong>
              <span>登录 macOS 后自动在菜单栏启动 Free Eggs；不需要时可随时关闭。</span>
            </div>
            <button
              class="switch"
              :class="{ on: autostart }"
              role="switch"
              :aria-checked="autostart"
              :disabled="autostartBusy"
              @click="toggleAutostart"
            >
              <span class="knob"></span>
            </button>
          </div>
        </div>
        <div v-if="!props.mobile" class="card">
          <div class="row">
            <div class="text">
              <strong>每日自动签到</strong>
              <span>开启后每天 06:00–09:00 错峰签到，由 launchd 触发，关掉窗口也会执行。</span>
            </div>
            <button
              class="switch"
              :class="{ on: schedule?.installed }"
              role="switch"
              :aria-checked="Boolean(schedule?.installed)"
              :disabled="busy"
              @click="toggleSchedule"
            >
              <span class="knob"></span>
            </button>
          </div>
          <div class="divider"></div>
          <div class="row">
            <div class="text">
              <strong>触发时间</strong>
              <span>06:00 / 07:30 / 09:00 三档；每个账号按 uid 与当天日期哈希分散到不同分钟。</span>
            </div>
            <span class="value">3 次 / 天</span>
          </div>
          <div class="divider"></div>
          <div class="row">
            <div class="text">
              <strong>网络与数据</strong>
              <span>只调用官方接口；不读写 WorkBuddy / CodeArts 客户端的数据目录。</span>
            </div>
          </div>
        </div>
        <div v-else class="card">
          <div class="row">
            <div class="text">
              <strong>签到提醒</strong>
              <span>每天固定时间发一条本地通知提醒你签到，不会自动领取。</span>
            </div>
            <button
              class="switch"
              :class="{ on: reminderEnabled }"
              role="switch"
              :aria-checked="reminderEnabled"
              :disabled="reminderBusy"
              @click="toggleReminder"
            >
              <span class="knob"></span>
            </button>
          </div>
          <template v-if="reminderEnabled">
            <div class="divider"></div>
            <div class="row">
              <div class="text">
                <strong>提醒时间</strong>
                <span>每天按这个时间提醒，设备重启后仍然有效。</span>
              </div>
              <input
                class="time-input"
                type="time"
                :value="reminderTime"
                @change="onReminderTimeChange"
              />
            </div>
          </template>
          <div class="divider"></div>
          <div class="row">
            <div class="text">
              <strong>网络与数据</strong>
              <span>只调用官方接口；数据保存在 App 沙盒内。</span>
            </div>
          </div>
        </div>
        <div class="card">
          <div class="row">
            <div class="text">
              <strong>脱敏显示账号 ID</strong>
              <span>悬停账号时只显示 ID 的前 4 位与后 4 位；默认开启。</span>
            </div>
            <button
              class="switch"
              :class="{ on: maskAccountIds }"
              role="switch"
              :aria-checked="maskAccountIds"
              @click="setMaskAccountIds(!maskAccountIds)"
            >
              <span class="knob"></span>
            </button>
          </div>
        </div>
        <p v-if="notice" class="notice">{{ notice }}</p>
      </template>

      <template v-else-if="tab === 'logs'">
        <header class="content-head">
          <div>
            <h1>签到日志</h1>
            <p class="lead">每次自动签到与一键签到的结果</p>
          </div>
          <button class="mini" :disabled="logsLoading" @click="loadLogs">
            {{ logsLoading ? "读取中…" : "刷新" }}
          </button>
        </header>
        <p v-if="logsError" class="notice err">{{ logsError }}</p>
        <p v-else-if="logsLoading" class="empty">读取中…</p>
        <p v-else-if="logs.length === 0" class="empty">
          还没有签到记录。开启每日自动签到后，结果会写在这里。
        </p>
        <ul v-else class="log-list">
          <li v-for="(entry, index) in [...logs].reverse()" :key="index" class="log-row">
            <span class="log-time">{{ logTime(entry.at) }}</span>
            <span class="log-name">{{ entry.nickname || entry.uid.slice(0, 8) }}</span>
            <span class="log-provider">{{ providerName(entry.provider) }}</span>
            <span class="tag" :class="'outcome-' + entry.outcome">
              {{ OUTCOME_LABELS[entry.outcome] ?? entry.outcome }}
            </span>
            <span v-if="entry.credit > 0" class="log-credit">+{{ entry.credit }}</span>
          </li>
        </ul>
      </template>

      <template v-else>
        <h1>关于</h1>
        <p class="lead">Free Eggs · 多供应商签到工具</p>
        <div class="card">
          <div class="row">
            <div class="text">
              <strong>版本</strong>
              <span>0.1.0 · Tauri 2 + Vue 3</span>
            </div>
          </div>
          <div class="divider"></div>
          <div class="row">
            <div class="text">
              <strong>凭证</strong>
              <span>只保存在本机 credentials.json（0600），不写日志、不上传。</span>
            </div>
          </div>
          <div class="divider"></div>
          <div class="row">
            <div class="text">
              <strong>数据目录</strong>
              <span class="mono">~/Library/Application Support/app.freeeggs</span>
            </div>
          </div>
        </div>
      </template>
    </section>
  </div>
</template>

<style scoped>
:global(html),
:global(body),
:global(#app) {
  height: 100%;
  margin: 0;
}

.settings {
  --bg: #191919;
  --panel: #222224;
  --card: #2a2a2d;
  --line: #3a3a3d;
  --text: #ededee;
  --muted: #9b9ba1;
  --accent: #2fd6bd;
  display: flex;
  height: 100vh;
  background: var(--bg);
  color: var(--text);
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC",
    "Helvetica Neue", sans-serif;
  font-size: 13px;
  -webkit-font-smoothing: antialiased;
  user-select: none;
}

.side {
  width: 196px;
  flex: 0 0 196px;
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 22px 12px 14px;
  background: var(--panel);
  border-right: 1px solid var(--line);
}

.back {
  margin-right: 8px;
  padding: 2px 4px;
  border: 0;
  background: transparent;
  color: var(--accent);
  font-size: 13px;
  cursor: pointer;
}

.side-title {
  display: flex;
  align-items: center;
  padding: 0 8px;
  font-size: 17px;
  font-weight: 700;
  letter-spacing: -0.01em;
}

.nav {
  display: flex;
  flex-direction: column;
  gap: 2px;
}

.nav-item {
  display: flex;
  align-items: center;
  gap: 9px;
  width: 100%;
  padding: 8px 10px;
  border: 0;
  border-radius: 8px;
  background: transparent;
  color: var(--text);
  font-size: 12.5px;
  text-align: left;
  cursor: pointer;
}

.nav-item:hover {
  background: rgba(255, 255, 255, 0.05);
}

.nav-item.active {
  background: rgba(255, 255, 255, 0.09);
  font-weight: 600;
}

.nav-item svg {
  color: var(--muted);
}

.nav-item.active svg {
  color: var(--text);
}

.side-foot {
  margin-top: auto;
  padding: 0 10px;
  color: var(--muted);
  font-size: 11px;
}

.content {
  flex: 1;
  min-width: 0;
  overflow-y: auto;
  padding: 26px 30px 30px;
}

.content-head {
  display: flex;
  align-items: flex-start;
  justify-content: space-between;
  gap: 12px;
}

h1 {
  margin: 0;
  font-size: 20px;
  letter-spacing: -0.01em;
}

.lead {
  margin: 6px 0 18px;
  color: var(--muted);
  font-size: 12px;
}

.card {
  background: var(--card);
  border: 1px solid var(--line);
  border-radius: 12px;
  padding: 2px 16px;
}

.card + .card {
  margin-top: 12px;
}

.row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 20px;
  padding: 14px 0;
}

.text {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.text strong {
  font-size: 13px;
  font-weight: 600;
}

.text span {
  color: var(--muted);
  font-size: 11.5px;
  line-height: 1.55;
}

.value {
  color: var(--muted);
  font-size: 11.5px;
  white-space: nowrap;
}

.mono {
  font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 10.5px !important;
  overflow-wrap: anywhere;
}

.divider {
  height: 1px;
  background: var(--line);
}

.time-input {
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 8px;
  color: var(--text);
  font-size: 12.5px;
  padding: 6px 8px;
}

.switch {
  flex: 0 0 auto;
  width: 40px;
  height: 24px;
  border-radius: 12px;
  border: 1px solid var(--line);
  background: var(--panel);
  padding: 2px;
  display: flex;
  align-items: center;
  cursor: pointer;
  transition: background 0.15s ease, border-color 0.15s ease;
}

.switch .knob {
  width: 18px;
  height: 18px;
  border-radius: 50%;
  background: #8d8d92;
  transition: transform 0.15s ease, background 0.15s ease;
}

.switch.on {
  background: var(--accent);
  border-color: var(--accent);
}

.switch.on .knob {
  transform: translateX(16px);
  background: #fff;
}

.switch:disabled {
  opacity: 0.6;
  cursor: default;
}

.notice {
  margin: 12px 2px 0;
  color: var(--muted);
  font-size: 11.5px;
}

.notice.err {
  color: #ff6b6b;
}

.mini {
  border: 1px solid var(--line);
  background: var(--panel);
  color: var(--text);
  padding: 6px 12px;
  border-radius: 8px;
  font-size: 12px;
  cursor: pointer;
}

.mini:disabled {
  opacity: 0.6;
  cursor: default;
}

.empty {
  margin: 18px 2px;
  color: var(--muted);
  font-size: 12px;
}

.log-list {
  list-style: none;
  margin: 4px 0 0;
  padding: 0;
}

.log-row {
  display: grid;
  grid-template-columns: 88px minmax(0, 1fr) 80px 86px 56px;
  gap: 10px;
  align-items: center;
  justify-items: start;
  padding: 9px 2px;
  border-bottom: 1px solid var(--line);
  font-size: 12px;
}

.log-time {
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}

.log-name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.log-provider {
  color: var(--muted);
}

.log-credit {
  color: var(--accent);
  font-weight: 600;
}

.tag {
  padding: 2px 7px;
  border-radius: 999px;
  border: 1px solid var(--line);
  color: var(--muted);
  font-size: 10.5px;
  white-space: nowrap;
}

.outcome-success {
  color: var(--accent);
  border-color: var(--accent);
}

.outcome-auth_expired {
  color: #f0b45c;
  border-color: #f0b45c;
}

.outcome-failed,
.outcome-network_error {
  color: #ff6b6b;
  border-color: #ff6b6b;
}

@media (prefers-color-scheme: light) {
  .settings {
    --bg: #f4f4f5;
    --panel: #fbfbfc;
    --card: #ffffff;
    --line: #e2e2e5;
    --text: #1d1d1f;
    --muted: #73737a;
    --accent: #10b394;
  }

  .nav-item:hover {
    background: rgba(0, 0, 0, 0.04);
  }

  .nav-item.active {
    background: rgba(0, 0, 0, 0.06);
  }

  .switch .knob {
    background: #b4b4ba;
  }
}

@media (max-width: 720px) {
  .settings {
    flex-direction: column;
    height: 100%;
    min-height: 100vh;
  }

  .side {
    width: auto;
    flex: 0 0 auto;
    gap: 8px;
    padding: 14px 12px 8px;
    border-right: 0;
    border-bottom: 1px solid var(--line);
  }

  .nav {
    flex-direction: row;
    gap: 4px;
  }

  .nav-item {
    flex: 1;
    justify-content: center;
  }

  .side-foot {
    display: none;
  }

  .content {
    padding: 16px 14px 28px;
  }
}
</style>
