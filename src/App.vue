<script setup lang="ts">
import { onBeforeUnmount, onMounted, reactive, ref } from "vue";
import {
  api,
  errorKind,
  errorMessage,
  type Account,
  type AccountView,
  type CheckinState,
  type StartAuth,
} from "./api";
import AccountList from "./views/AccountList.vue";
import AddAccount from "./views/AddAccount.vue";

const accounts = ref<AccountView[]>([]);
const loading = ref(true);
const error = ref("");
const toast = ref("");
const showAdd = ref(false);
const initialAuth = ref<StartAuth | null>(null);
const expectedUid = ref<string | null>(null);
const addProvider = ref("workbuddy");
const statuses = reactive<Record<string, CheckinState>>({});
const claiming = reactive(new Set<string>());
const refreshing = ref(false);
const claimingAll = ref(false);
const schedule = ref<import("./api").ScheduleStatus | null>(null);
let toastTimer: number | undefined;
/// 窗口重新获得焦点时，距上次刷新不足这个间隔就跳过，避免频繁切窗口反复打接口。
const FOCUS_REFRESH_MS = 5 * 60 * 1000;
let lastRefreshAt = Date.now();

onMounted(async () => {
  window.addEventListener("focus", onWindowFocus);
  await refresh(true);
  void loadSchedule();
  try {
    const pending = await api.pendingAuth();
    if (pending) {
      initialAuth.value = pending;
      expectedUid.value = null;
      showAdd.value = true;
    }
  } catch (err) {
    error.value = errorMessage(err);
  }
});

onBeforeUnmount(() => {
  window.removeEventListener("focus", onWindowFocus);
});

/// 从浏览器/别的 App 切回来时刷新，但最多每 5 分钟一次。
async function onWindowFocus() {
  if (Date.now() - lastRefreshAt < FOCUS_REFRESH_MS) return;
  await refresh();
  const uids = accounts.value
    .filter((account) => account.enabled && account.has_credential)
    .map((account) => account.uid);
  if (uids.length > 0) void loadStatuses(uids);
}

async function refresh(initial = false) {
  if (initial) loading.value = true;
  try {
    accounts.value = await api.listAccounts();
    lastRefreshAt = Date.now();
    error.value = "";
    void primeStatuses();
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    loading.value = false;
  }
}

/// 只补查还没有状态的账号；编辑备注、增删之后不会重复打接口。
async function primeStatuses() {
  const pending: string[] = [];
  for (const account of accounts.value) {
    if (!account.enabled) {
      statuses[account.uid] = { state: "disabled" };
      continue;
    }
    // 是否过期交给后端判断：CodeArts 的临时凭证只有 1 小时，但能自动续期。
    if (!account.has_credential) {
      statuses[account.uid] = {
        state: "auth",
        message: "授权已过期，请重新授权",
      };
      continue;
    }
    const current = statuses[account.uid];
    if (!current || current.state === "disabled") pending.push(account.uid);
  }
  if (pending.length > 0) await loadStatuses(pending);
}

async function loadSchedule() {
  try {
    schedule.value = await api.scheduleStatus();
  } catch (err) {
    // 调度状态读不到不影响账号列表。
    schedule.value = null;
    console.warn("读取调度状态失败", err);
  }
}

async function toggleSchedule() {
  try {
    schedule.value = schedule.value?.installed
      ? await api.uninstallSchedule()
      : await api.installSchedule();
    flash(schedule.value.installed ? "已开启每日自动签到" : "已关闭每日自动签到");
  } catch (err) {
    error.value = errorMessage(err);
  }
}

/// 一键签到：后端串行/并发闸门都在 signer 里，前端只负责禁用与汇总。
async function claimAll() {
  if (claimingAll.value) return;
  claimingAll.value = true;
  try {
    const results = await api.claimAll();
    if (results.length === 0) {
      flash("没有可签到的账号");
      return;
    }
    const count = (outcome: string) =>
      results.filter((entry) => entry.outcome === outcome).length;
    const success = count("success");
    const already = count("already");
    const inactive = count("inactive");
    const failed = results.length - success - already - inactive;
    const parts = [`成功 ${success}`, `已签 ${already}`];
    if (inactive > 0) parts.push(`未开放 ${inactive}`);
    if (failed > 0) parts.push(`需处理 ${failed}`);
    flash(`一键签到完成：${parts.join("，")}`);
    for (const key of Object.keys(statuses)) delete statuses[key];
    await primeStatuses();
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    claimingAll.value = false;
  }
}

/// 手动刷新：重新读账号列表，并把所有可查账号的状态重新拉一遍。
async function manualRefresh() {
  if (refreshing.value) return;
  refreshing.value = true;
  try {
    accounts.value = await api.listAccounts();
    lastRefreshAt = Date.now();
    error.value = "";
    for (const key of Object.keys(statuses)) delete statuses[key];
    await primeStatuses();
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    refreshing.value = false;
  }
}

async function loadStatuses(uids: string[]) {
  const queue = [...uids];
  const worker = async () => {
    while (queue.length > 0) {
      const uid = queue.shift();
      if (uid) await loadStatus(uid);
    }
  };
  const size = Math.min(3, queue.length);
  await Promise.all(Array.from({ length: size }, worker));
}

async function loadStatus(uid: string) {
  statuses[uid] = { state: "loading" };
  try {
    statuses[uid] = { state: "ready", view: await api.checkinStatus(uid) };
  } catch (err) {
    const message = errorMessage(err);
    statuses[uid] = errorKind(err) === "auth_expired"
      ? { state: "auth", message }
      : { state: "error", message };
  }
}

async function claim(account: AccountView) {
  if (claiming.has(account.uid)) return;
  claiming.add(account.uid);
  try {
    const result = await api.claimCheckin(account.uid);
    if (result.outcome === "success") {
      flash(`签到成功，+${result.credit} 积分`);
    } else if (result.outcome === "already") {
      flash("今天已经签过到了");
    } else if (result.outcome === "inactive") {
      flash("活动未开放，暂时不能签到");
    } else if (result.outcome === "auth_expired") {
      error.value = result.message || "授权已失效，请重新授权";
    } else {
      error.value = result.message || "签到失败，请稍后再试";
    }
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    claiming.delete(account.uid);
    await loadStatus(account.uid);
  }
}

function flash(message: string) {
  toast.value = message;
  if (toastTimer !== undefined) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (toast.value = ""), 2200);
}

function openAdd(provider = "") {
  addProvider.value = provider;
  expectedUid.value = null;
  initialAuth.value = null;
  error.value = "";
  showAdd.value = true;
}

function reauth(uid: string) {
  const account = accounts.value.find((item) => item.uid === uid);
  addProvider.value = account?.provider ?? "workbuddy";
  expectedUid.value = addProvider.value === "workbuddy" ? uid : null;
  initialAuth.value = null;
  error.value = "";
  showAdd.value = true;
}

async function onAdded(account: Account, resumed: boolean) {
  showAdd.value = false;
  initialAuth.value = null;
  expectedUid.value = null;
  delete statuses[account.uid];
  await refresh();
  flash(resumed ? "授权已刷新" : `已添加 ${account.nickname || "账号"}`);
}

async function toggle(account: AccountView) {
  try {
    await api.setAccountEnabled(account.uid, !account.enabled);
    await refresh();
    flash(account.enabled ? "已停用" : "已启用");
  } catch (err) {
    error.value = errorMessage(err);
  }
}

async function remove(account: AccountView) {
  try {
    await api.deleteAccount(account.uid);
    delete statuses[account.uid];
    await refresh();
    flash("已删除，本地凭证同时清除");
  } catch (err) {
    error.value = errorMessage(err);
  }
}

async function saveNote(uid: string, note: string | null) {
  try {
    await api.setAccountNote(uid, note);
    await refresh();
  } catch (err) {
    error.value = errorMessage(err);
  }
}
</script>

<template>
  <div class="app">
    <header class="top">
      <div class="brand">
        <span class="mark">WB</span>
        <div class="brand-text">
          <strong>WBCheckin</strong>
          <span>多供应商账号签到</span>
        </div>
      </div>
      <div class="stage">M1 · 账号管理</div>
    </header>

    <main>
      <div v-if="loading" class="loading">正在读取本地账号…</div>
      <AccountList
        v-else
        :accounts="accounts"
        @add="openAdd()"
        @refresh="manualRefresh"
        :refreshing="refreshing"
        :claiming-all="claimingAll"
        :schedule="schedule"
        @claim-all="claimAll"
        @toggle-schedule="toggleSchedule"
        @reauth="reauth"
        @toggle="toggle"
        @remove="remove"
        @note="saveNote"
        :statuses="statuses"
        :claiming="claiming"
        @claim="claim"
        @refresh-status="loadStatus"
      />
    </main>

    <div v-if="error" class="banner" role="alert">
      <span class="banner-mark">!</span>
      <span class="banner-text">{{ error }}</span>
      <button class="banner-close" title="关闭" @click="error = ''">✕</button>
    </div>

    <div v-if="toast" class="toast">{{ toast }}</div>

    <AddAccount
      v-if="showAdd"
      :provider="addProvider"
      :initial="initialAuth"
      :expected-uid="expectedUid"
      @close="showAdd = false"
      @done="onAdded"
    />
  </div>
</template>

<style>
:root {
  color-scheme: light dark;
  --bg: #f4f5f7;
  --panel: #ffffff;
  --text: #1d1f23;
  --text-2: #3c4149;
  --muted: #7a808a;
  --line: rgba(20, 24, 31, 0.09);
  --line-strong: rgba(20, 24, 31, 0.18);
  --soft: rgba(20, 24, 31, 0.035);
  --hover: rgba(20, 24, 31, 0.06);
  --row-hover: rgba(20, 24, 31, 0.025);
  --input: #ffffff;
  --accent: #2f6fed;
  --accent-hover: #245fd6;

  font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC",
    "Helvetica Neue", sans-serif;
  font-size: 14px;
  color: var(--text);
  background: var(--bg);
  -webkit-font-smoothing: antialiased;
  text-rendering: optimizeLegibility;
}

@media (prefers-color-scheme: dark) {
  :root {
    --bg: #17181b;
    --panel: #23252a;
    --text: #f2f3f5;
    --text-2: #cfd2d8;
    --muted: #8f949d;
    --line: rgba(255, 255, 255, 0.1);
    --line-strong: rgba(255, 255, 255, 0.2);
    --soft: rgba(255, 255, 255, 0.055);
    --hover: rgba(255, 255, 255, 0.085);
    --row-hover: rgba(255, 255, 255, 0.035);
    --input: #1b1d21;
    --accent: #4c8dff;
    --accent-hover: #6aa0ff;
  }
}

* {
  box-sizing: border-box;
}

html,
body,
#app {
  margin: 0;
  min-height: 100%;
}

body {
  background: var(--bg);
}

button,
input {
  font-family: inherit;
}

.app {
  min-height: 100vh;
  display: flex;
  flex-direction: column;
  padding: 24px 28px 20px;
  background:
    radial-gradient(120% 80% at 50% -20%, rgba(47, 111, 237, 0.07), transparent 60%),
    var(--bg);
}

.top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 24px;
  user-select: none;
}

.brand {
  display: flex;
  align-items: center;
  gap: 11px;
}

.mark {
  width: 32px;
  height: 32px;
  border-radius: 9px;
  display: grid;
  place-items: center;
  color: #fff;
  font-size: 11.5px;
  font-weight: 700;
  letter-spacing: 0.02em;
  background: linear-gradient(145deg, #4c8dff, #2f5cd6);
  box-shadow: 0 2px 6px rgba(47, 92, 214, 0.32);
}

.brand-text {
  display: flex;
  flex-direction: column;
  line-height: 1.2;
}

.brand-text strong {
  font-size: 14.5px;
  letter-spacing: -0.01em;
}

.brand-text span {
  font-size: 11.5px;
  color: var(--muted);
}

.stage {
  font-size: 11px;
  color: var(--muted);
  border: 1px solid var(--line);
  background: var(--panel);
  padding: 3px 9px;
  border-radius: 999px;
  user-select: none;
}

main {
  flex: 1;
  display: flex;
  flex-direction: column;
}

.loading {
  margin: auto;
  color: var(--muted);
  font-size: 13px;
}

.banner {
  position: fixed;
  left: 50%;
  bottom: 18px;
  transform: translateX(-50%);
  width: min(620px, calc(100% - 40px));
  display: flex;
  align-items: center;
  gap: 9px;
  background: #fff1f1;
  border: 1px solid rgba(208, 69, 76, 0.3);
  color: #8f2c31;
  border-radius: 10px;
  padding: 10px 12px;
  font-size: 12.5px;
  box-shadow: 0 8px 24px rgba(0, 0, 0, 0.12);
  z-index: 60;
}

@media (prefers-color-scheme: dark) {
  .banner {
    background: #3a2224;
    color: #ffb3b8;
  }
}

.banner-mark {
  width: 17px;
  height: 17px;
  border-radius: 50%;
  background: #d0454c;
  color: #fff;
  display: grid;
  place-items: center;
  font-size: 11px;
  font-weight: 700;
  flex: none;
}

.banner-text {
  flex: 1;
  line-height: 1.5;
}

.banner-close {
  border: 0;
  background: transparent;
  color: inherit;
  opacity: 0.7;
  cursor: pointer;
  font-size: 12px;
}

.toast {
  position: fixed;
  left: 50%;
  bottom: 18px;
  transform: translateX(-50%);
  background: rgba(32, 34, 39, 0.92);
  color: #fff;
  padding: 8px 14px;
  border-radius: 999px;
  font-size: 12.5px;
  z-index: 70;
  animation: toast-in 0.16s ease-out;
}

@keyframes toast-in {
  from {
    opacity: 0;
    transform: translate(-50%, 4px);
  }
}
</style>