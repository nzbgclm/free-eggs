<script setup lang="ts">
import { onMounted, ref } from "vue";
import { getVersion } from "@tauri-apps/api/app";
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

const props = defineProps<{ mobile?: boolean; embedded?: boolean }>();
const emit = defineEmits<{ (e: "subpage", open: boolean): void }>();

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
/// 版本号来自 package.json（构建时写进 App 元数据），界面不再硬编码。
const version = ref("");
const subpage = ref<"logs" | "about" | "privacy" | null>(null);
/// 隐私政策是从哪进来的：手机上从「关于」进，桌面端直接从设置页进；
/// 返回时要按原路退回，不能一律回到「关于」。
const privacyFrom = ref<"about" | null>(null);

function openLogs() {
  subpage.value = "logs";
  emit("subpage", true);
  void loadLogs();
}

function openAbout() {
  subpage.value = "about";
  emit("subpage", true);
}

function openPrivacy() {
  privacyFrom.value = subpage.value === "about" ? "about" : null;
  subpage.value = "privacy";
  emit("subpage", true);
}

function closeSubpage() {
  subpage.value = null;
  emit("subpage", false);
}

function backSubpage() {
  if (subpage.value === "privacy" && privacyFrom.value === "about") {
    subpage.value = "about";
    return;
  }
  closeSubpage();
}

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
  void loadLogs();
  void syncReminderPending();
  void loadVersion();
});

async function loadVersion() {
  try {
    version.value = await getVersion();
  } catch {
    version.value = "—";
  }
}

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
  <div class="settings" :class="{ embedded: props.embedded }">
    <div v-if="subpage" class="subpage">
      <header class="sub-head">
        <button class="back" aria-label="返回" @click="backSubpage">
          <svg
            viewBox="0 0 24 24"
            width="20"
            height="20"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M15 5l-7 7 7 7" />
          </svg>
        </button>
        <h1>{{ subpage === "logs" ? "签到日志" : subpage === "privacy" ? "隐私政策" : "关于" }}</h1>
        <button v-if="subpage === 'logs'" class="mini" :disabled="logsLoading" @click="loadLogs">
          {{ logsLoading ? "读取中…" : "刷新" }}
        </button>
      </header>
      <template v-if="subpage === 'logs'">
        <p v-if="logsLoading" class="empty">读取中…</p>
        <p v-else-if="logsError" class="notice err">{{ logsError }}</p>
        <p v-else-if="logs.length === 0" class="empty">还没有签到记录。</p>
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
      <template v-else-if="subpage === 'privacy'">
        <div class="card policy">
          <p>Free Eggs 是一个完全在本机运行的签到工具，不提供云端服务。</p>
          <ul>
            <li>不收集、不上传账号、密码或登录 Cookie。</li>
            <li>登录凭证只保存在本机：macOS 为权限 0600 的文件，iOS 为 App 沙盒内；不会写入日志。</li>
            <li>只调用你已授权账号对应的官方接口，用于签到、宠物旅行与积分查询。</li>
            <li>没有遥测、广告或第三方数据上报。</li>
            <li>删除账号会同时删除本机凭证；卸载后数据留在系统沙盒目录，可手动删除。</li>
          </ul>
          <p class="policy-meta">更新于 2026-11-28</p>
        </div>
      </template>
      <template v-else>
        <div class="card">
          <div class="row">
            <div class="text">
              <strong>Free Eggs</strong>
              <span>多供应商签到工具 · {{ version }}</span>
            </div>
          </div>
        </div>
        <button class="card entry" @click="openPrivacy">
          <div class="text">
            <strong>隐私政策</strong>
            <span>数据只留在本机，不采集、不上传</span>
          </div>
          <svg
            viewBox="0 0 24 24"
            width="18"
            height="18"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M9 5l7 7-7 7" />
          </svg>
        </button>
      </template>
    </div>

    <template v-else>
    <header class="intro">
      <h1>设置</h1>
      <p class="sub">自动化、提醒与本地数据</p>
    </header>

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
          <span>固定时间发一条本地通知提醒，不会自动领取。</span>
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

    <div v-if="!props.mobile" class="card">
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

    <p v-if="notice && !props.mobile" class="notice">{{ notice }}</p>

    <button class="card entry" @click="openLogs">
      <div class="text">
        <strong>签到日志</strong>
        <span>查看自动签到与一键签到的结果</span>
      </div>
      <svg
        viewBox="0 0 24 24"
        width="18"
        height="18"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="M9 5l7 7-7 7" />
      </svg>
    </button>
    <button v-if="props.mobile" class="card entry" @click="openAbout">
      <div class="text">
        <strong>关于</strong>
        <span>版本与更多信息</span>
      </div>
      <svg
        viewBox="0 0 24 24"
        width="18"
        height="18"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="M9 5l7 7-7 7" />
      </svg>
    </button>

    <template v-if="!props.mobile">
    <h2>关于</h2>
    <div class="card">
      <div class="row">
        <div class="text">
          <strong>版本</strong>
          <span>{{ version }} · Tauri 2 + Vue 3</span>
        </div>
      </div>
      <template v-if="!props.mobile">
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
      </template>
    </div>
    <button class="card entry" @click="openPrivacy">
      <div class="text">
        <strong>隐私政策</strong>
        <span>数据只留在本机，不采集、不上传</span>
      </div>
      <svg
        viewBox="0 0 24 24"
        width="18"
        height="18"
        fill="none"
        stroke="currentColor"
        stroke-width="2"
        stroke-linecap="round"
        stroke-linejoin="round"
        aria-hidden="true"
      >
        <path d="M9 5l7 7-7 7" />
      </svg>
    </button>
    </template>
    </template>
    <footer v-if="!subpage" class="settings-foot">Free Eggs v{{ version }} · naozi</footer>
  </div>
</template>

<style scoped>

.settings-foot {
  margin-top: auto;
  padding: 18px 0 4px;
  text-align: center;
  font-size: 11.5px;
  color: var(--muted);
  letter-spacing: 0.02em;
}

.policy p {
  margin: 0 0 10px;
  line-height: 1.65;
}

.policy ul {
  margin: 0 0 12px;
  padding-left: 18px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  line-height: 1.55;
  color: var(--muted);
}

.policy li {
  list-style: disc;
}

.policy-meta {
  color: var(--muted);
  font-size: 11.5px;
}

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
  flex-direction: column;
  gap: 14px;
  background: var(--bg);
  color: var(--text);
  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC",
    "Helvetica Neue", sans-serif;
  font-size: 13px;
  -webkit-font-smoothing: antialiased;
  user-select: none;
}

.settings:not(.embedded) {
  height: 100vh;
  overflow-y: auto;
  padding: 26px 30px 40px;
}

.settings.embedded {
  padding: 0 0 8px;
}

.subpage {
  display: flex;
  flex-direction: column;
  gap: 12px;
  min-height: 100%;
  padding: 4px 0 12px;
}

.sub-head {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: center;
  min-height: 38px;
}

.sub-head h1 {
  position: absolute;
  left: 50%;
  transform: translateX(-50%);
  margin: 0;
  font-size: 18px;
  letter-spacing: -0.01em;
  text-align: center;
  white-space: nowrap;
}

.sub-head .back {
  position: absolute;
  left: 0;
}

.sub-head .mini {
  position: absolute;
  right: 0;
}

.back {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 38px;
  height: 38px;
  flex: 0 0 38px;
  border: 1px solid var(--line);
  border-radius: 50%;
  background: var(--panel);
  color: var(--text);
  cursor: pointer;
}

.entry {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  width: 100%;
  min-height: 72px;
  padding: 16px;
  color: var(--text);
  text-align: left;
  cursor: pointer;
}

.entry .text span {
  color: var(--muted);
  font-size: 11.5px;
}

.intro h1 {
  margin: 0;
  font-size: 26px;
  letter-spacing: -0.02em;
}

.sub {
  margin: 6px 0 0;
  color: var(--muted);
  font-size: 12px;
}

h2 {
  margin: 6px 0 0;
  font-size: 15px;
  letter-spacing: -0.01em;
}

.section-head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-top: 6px;
}

.card {
  background: var(--card);
  border: 1px solid var(--line);
  border-radius: 12px;
  padding: 2px 16px;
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
  border: 1px solid var(--line);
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
  margin: 0 2px;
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
  margin: 4px 2px 10px;
  color: var(--muted);
  font-size: 12px;
}

.log-list {
  list-style: none;
  margin: 0;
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

  .switch .knob {
    background: #b4b4ba;
  }
}

@media (max-width: 720px) {
  .settings.embedded {
    padding: 0 0 4px;
    min-height: calc(100dvh - 190px);
  }

  .row {
    gap: 14px;
  }

  .log-row {
    grid-template-columns: minmax(0, 1fr) auto;
    row-gap: 2px;
    padding: 10px 2px;
  }

  .log-time {
    grid-column: 1 / -1;
    font-size: 10.5px;
  }

  .log-provider {
    display: none;
  }
}
</style>