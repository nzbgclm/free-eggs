<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, reactive, ref } from "vue";
import { listen } from "@tauri-apps/api/event";
import { isPermissionGranted, requestPermission } from "@tauri-apps/plugin-notification";
import {
  api,
  errorKind,
  errorMessage,
  type Account,
  type AccountView,
  type CheckinState,
  type StartAuth,
  type TravelDepartResult,
} from "./api";
import AccountList from "./views/AccountList.vue";
import CreditsPage from "./views/CreditsPage.vue";
import AddAccount from "./views/AddAccount.vue";
import SettingsPage from "./views/SettingsPage.vue";
import StatsPage from "./views/StatsPage.vue";
import TravelModal from "./views/TravelModal.vue";

const accounts = ref<AccountView[]>([]);
const loading = ref(true);
const error = ref("");
const toast = ref("");
const showAdd = ref(false);
/// 桌面端没有 tabbar，积分明细页用这个开关在「签到列表 / 积分明细」之间切换。
const desktopCredits = ref(false);
/// iOS 数据页点供应商卡片进入的二级积分明细页；null 表示不在二级页。
const creditsProvider = ref<string | null>(null);
const travelAccount = ref<AccountView | null>(null);
const settingsSub = ref(false);
type TabId = "checkin" | "data" | "settings";
const activeTab = ref<TabId>("checkin");
const statsMounted = ref(false);
const settingsMounted = ref(false);
const tabIndex = computed(() => tabs.findIndex((tab) => tab.id === activeTab.value));
const tabs: { id: TabId; label: string }[] = [
  { id: "checkin", label: "签到" },
  { id: "data", label: "数据" },
  { id: "settings", label: "设置" },
];
const isIOS = /iPhone|iPad|iPod/.test(navigator.userAgent) ||
  (navigator.maxTouchPoints > 1 && /Macintosh/.test(navigator.userAgent));
const initialAuth = ref<StartAuth | null>(null);
const expectedUid = ref<string | null>(null);
const addProvider = ref("workbuddy");
const statuses = reactive<Record<string, CheckinState>>({});
const claiming = reactive(new Set<string>());


const refreshing = ref(false);
const claimingAll = ref(false);
const travelingAll = ref(false);
let toastTimer: number | undefined;
let unlistenSignAll: (() => void) | undefined;
/// 窗口重新获得焦点时，距上次刷新不足这个间隔就跳过，避免频繁切窗口反复打接口。
const FOCUS_REFRESH_MS = 5 * 60 * 1000;
let lastRefreshAt = Date.now();

onMounted(async () => {
  // iOS 只在用户打开签到提醒时才申请通知权限，避免首次启动就弹系统框。
  if (!isIOS) void ensureNotificationPermission();
  window.addEventListener("focus", onWindowFocus);
  unlistenSignAll = await listen<{ total: number; success: number; already: number }>(
    "sign-all-done",
    async (event) => {
      await refresh();
      const { total, success, already } = event.payload;
      flash(total === 0 ? "没有可签到的账号" : `菜单栏签到：成功 ${success} · 已签 ${already}`);
    },
  );
  await refresh(true);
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

async function ensureNotificationPermission() {
  try {
    if (!(await isPermissionGranted())) {
      await requestPermission();
    }
  } catch {
    // 平台不支持通知时忽略，不影响主流程。
  }
}

onBeforeUnmount(() => {
  window.removeEventListener("focus", onWindowFocus);
  unlistenSignAll?.();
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
async function primeStatuses(force = false) {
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
    if (force || !current || current.state === "disabled") pending.push(account.uid);
  }
  if (pending.length > 0) await loadStatuses(pending);
}

/// 一键签到：后端串行/并发闸门都在 signer 里，前端只负责禁用与汇总。
async function departAllQuiet(): Promise<TravelDepartResult[]> {
  try {
    return await api.workbuddyTravelDepartAll();
  } catch {
    return [];
  }
}

/// WorkBuddy 卡片上的「一键派出」：不做签到，只把能出发的宠物派出去
/// （归来的先领奖励）。汇总文案与一键签到里的旅行部分一致。
async function travelAll() {
  if (travelingAll.value) return;
  travelingAll.value = true;
  try {
    const departures = await api.workbuddyTravelDepartAll();
    const departed = departures.filter((result) => result.outcome === "departed");
    const travelCredit = departures.reduce(
      (total, result) => total + (result.claimedCredit || 0),
      0,
    );
    const parts: string[] = [];
    if (travelCredit > 0) parts.push(`领取旅行奖励 +${travelCredit}`);
    if (departed.length > 0) parts.push(`派出 ${departed.length} 只宠物`);
    flash(parts.length > 0 ? parts.join("；") : "没有可派出的宠物");
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    travelingAll.value = false;
  }
}

async function claimAll() {
  if (claimingAll.value) return;
  claimingAll.value = true;
  try {
    const results = await api.claimAll();
    let summary = "没有可签到的账号";
    if (results.length > 0) {
      const count = (outcome: string) =>
        results.filter((entry) => entry.outcome === outcome).length;
      const success = count("success");
      const already = count("already");
      const inactive = count("inactive");
      const failed = results.length - success - already - inactive;
      const parts = [`成功 ${success}`, `已签 ${already}`];
      if (inactive > 0) parts.push(`未开放 ${inactive}`);
      if (failed > 0) parts.push(`需处理 ${failed}`);
      summary = `一键签到完成：${parts.join("，")}`;
    }
    // 顺带把今天还能出发的 WorkBuddy 宠物派出去；失败不影响签到结果。
    const departures = await departAllQuiet();
    const departed = departures.filter((result) => result.outcome === "departed");
    const travelCredit = departures.reduce(
      (total, result) => total + (result.claimedCredit || 0),
      0,
    );
    if (travelCredit > 0) {
      summary += `；领取旅行奖励 +${travelCredit}`;
    }
    if (departed.length > 0) {
      summary += `；派出 ${departed.length} 只宠物`;
    }
    flash(summary);
    // 保留旧状态直到新状态返回，避免中途把「一键签到」重新点亮。
    await primeStatuses(true);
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
    // 不先清空状态：清空会让所有账号短暂变成「未知」，一键签到又变为可点。
    await primeStatuses(true);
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
  // 已有结果时不要先切成 loading：刷新期间按钮/徽标应保持旧值，完成后一次性更新。
  if (statuses[uid]?.state !== "ready") statuses[uid] = { state: "loading" };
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

function selectTab(id: TabId) {
  if (id === "data") statsMounted.value = true;
  if (id === "settings") settingsMounted.value = true;
  // 切换主 tab 时退出积分明细二级页。
  creditsProvider.value = null;
  activeTab.value = id;
}

function openProviderCredits(provider: string) {
  creditsProvider.value = provider;
}

function openSettings() {
  if (isIOS) {
    selectTab("settings");
    return;
  }
  void api.openSettings().catch((err) => (error.value = errorMessage(err)));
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
  <div class="app" :class="{ 'ios-tabs': isIOS }">
    <header v-if="!isIOS || activeTab === 'checkin'" class="top">
      <div class="brand">
        <div class="brand-text">
          <strong>Free Eggs</strong>
          <span>多供应商账号签到</span>
        </div>
      </div>
      <div class="top-actions">
        <button
          v-if="isIOS && activeTab === 'checkin'"
          class="add-glass"
          title="添加账号"
          aria-label="添加账号"
          @click="openAdd()"
        >
          <svg
            viewBox="0 0 24 24"
            width="22"
            height="22"
            fill="none"
            stroke="currentColor"
            stroke-width="2.2"
            stroke-linecap="round"
            aria-hidden="true"
          >
            <path d="M12 5v14M5 12h14" />
          </svg>
        </button>
        <button v-if="!isIOS" class="gear" title="积分明细" aria-label="积分明细" @click="desktopCredits = true">
          <svg
            viewBox="0 0 24 24"
            width="28"
            height="28"
            fill="none"
            stroke="currentColor"
            stroke-width="2"
            stroke-linecap="round"
            stroke-linejoin="round"
            aria-hidden="true"
          >
            <path d="M12 2v20" />
            <path d="M17 5H9.5a3.5 3.5 0 0 0 0 7h5a3.5 3.5 0 0 1 0 7H6" />
          </svg>
        </button>
        <button v-if="!isIOS" class="gear" title="设置" aria-label="设置" @click="openSettings">
          <svg
            viewBox="0 0 24 24"
            width="28"
            height="28"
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
        </button>
      </div>
    </header>

    <main :class="{ 'with-tabbar': isIOS }">
      <div v-if="loading && (!isIOS || activeTab === 'checkin')" class="loading">
        正在读取本地账号…
      </div>
      <AccountList
        v-if="!loading"
        v-show="isIOS ? activeTab === 'checkin' : !desktopCredits"
        :accounts="accounts"
        :hide-add="isIOS"
        @add="openAdd()"
        @refresh="manualRefresh"
        :refreshing="refreshing"
        :claiming-all="claimingAll"
        @claim-all="claimAll"
        :traveling-all="travelingAll"
        @travel-all="travelAll"
        @reauth="reauth"
        @toggle="toggle"
        @remove="remove"
        @note="saveNote"
        :statuses="statuses"
        :claiming="claiming"
        @claim="claim"
        @refresh-status="loadStatus"
        @travel="travelAccount = $event"
      />
      <StatsPage
        v-if="isIOS && statsMounted"
        v-show="activeTab === 'data' && !creditsProvider"
        :accounts="accounts"
        :statuses="statuses"
        @open-provider="openProviderCredits"
      />
      <CreditsPage
        v-if="isIOS && creditsProvider"
        :provider="creditsProvider"
        @close="creditsProvider = null"
      />
      <CreditsPage
        v-if="!isIOS && desktopCredits"
        desktop
        @close="desktopCredits = false"
      />
      <SettingsPage
        v-if="isIOS && settingsMounted"
        v-show="activeTab === 'settings'"
        mobile
        embedded
        @close="selectTab('checkin')"
        @subpage="settingsSub = $event"
      />
    </main>

    <nav v-if="isIOS && !showAdd && !settingsSub && !creditsProvider" class="tabbar" aria-label="主导航">
      <span
        class="tab-pill"
        :style="{ transform: `translateX(${tabIndex * 100}%)` }"
        aria-hidden="true"
      ></span>
      <button
        v-for="tab in tabs"
        :key="tab.id"
        class="tab"
        :class="{ active: activeTab === tab.id }"
        @click="selectTab(tab.id)"
      >
        <svg
          v-if="tab.id === 'checkin'"
          viewBox="0 0 24 24"
          width="24"
          height="24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <circle cx="12" cy="12" r="9" />
          <polyline points="8.2 12.2 10.9 14.9 15.9 9.6" />
        </svg>
        <svg
          v-else-if="tab.id === 'data'"
          viewBox="0 0 24 24"
          width="24"
          height="24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <path d="M5 20V11" />
          <path d="M12 20V4" />
          <path d="M19 20v-6" />
        </svg>
        <svg
          v-else
          viewBox="0 0 24 24"
          width="24"
          height="24"
          fill="none"
          stroke="currentColor"
          stroke-width="1.8"
          stroke-linecap="round"
          stroke-linejoin="round"
          aria-hidden="true"
        >
          <circle cx="12" cy="12" r="3" />
          <path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" />
        </svg>
        <span>{{ tab.label }}</span>
      </button>
    </nav>

    <div v-if="error" class="banner" role="alert">
      <span class="banner-mark">!</span>
      <span class="banner-text">{{ error }}</span>
      <button class="banner-close" title="关闭" @click="error = ''">✕</button>
    </div>

    <div v-if="toast" class="toast">{{ toast }}</div>

    <TravelModal
      v-if="travelAccount"
      :account="travelAccount"
      @close="travelAccount = null"
    />

    <AddAccount
      v-if="showAdd"
      :provider="addProvider"
      :initial="initialAuth"
      :ios="isIOS"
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

@media (prefers-color-scheme: dark) {
  .add-glass {
    border-color: rgba(255, 255, 255, 0.14);
    background: rgba(28, 29, 33, 0.5);
    box-shadow:
      0 6px 18px rgba(0, 0, 0, 0.34),
      inset 0 1px 0 rgba(255, 255, 255, 0.08);
  }

  .tabbar {
    background: linear-gradient(160deg, rgba(58, 60, 68, 0.42), rgba(28, 30, 36, 0.3));
    border-color: rgba(255, 255, 255, 0.16);
    box-shadow:
      0 10px 30px rgba(0, 0, 0, 0.4),
      inset 0 1px 1px rgba(255, 255, 255, 0.14);
  }

  .tab-pill {
    background: rgba(76, 141, 255, 0.2);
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
  /* iOS 上禁止双击缩放与橡皮筋缩放，避免界面被放大。 */
  touch-action: manipulation;
  -webkit-text-size-adjust: 100%;
}

body {
  background: var(--bg);
}

button,
input {
  font-family: inherit;
}

button {
  -webkit-tap-highlight-color: transparent;
}

button:focus:not(:focus-visible) {
  outline: none;
}

button:focus-visible {
  outline: 2px solid var(--accent);
  outline-offset: 2px;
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
}

.brand-text {
  display: flex;
  flex-direction: column;
  line-height: 1.2;
}

.brand-text strong {
  font-size: 21px;
  letter-spacing: -0.02em;
}

.brand-text span {
  font-size: 11.5px;
  color: var(--muted);
}

.top-actions {
  display: flex;
  align-items: center;
  gap: 10px;
}

.add-glass,
.gear {
  display: grid;
  place-items: center;
  width: 44px;
  height: 44px;
  color: var(--muted);
  border: 1px solid var(--line);
  background: var(--panel);
  padding: 0;
  border-radius: 999px;
  cursor: pointer;
  user-select: none;
}

.add-glass {
  width: 44px;
  height: 44px;
  color: var(--accent);
  border: 1px solid rgba(255, 255, 255, 0.62);
  background: transparent;
  -webkit-backdrop-filter: blur(22px) saturate(180%);
  backdrop-filter: blur(22px) saturate(180%);
  box-shadow:
    0 6px 18px rgba(20, 24, 31, 0.12),
    inset 0 1px 0 rgba(255, 255, 255, 0.6);
}

@media (hover: hover) and (pointer: fine) {
  .gear:hover {
    color: var(--text);
    border-color: var(--line-strong);
  }

  .add-glass:hover {
    background: rgba(252, 252, 254, 0.72);
  }
}

.add-glass:active {
  background: rgba(252, 252, 254, 0.85);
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

@media (max-width: 720px) {
  .app {
    padding: 0;
  }

  .top {
    padding: 14px 14px 10px;
    gap: 10px;
  }

  .brand-text span {
    display: none;
  }

  html,
  body,
  #app {
    height: 100%;
    overflow: hidden;
  }

  .app {
    height: 100%;
    min-height: 0;
    padding-top: env(safe-area-inset-top);
  }

  main {
    flex: 1;
    min-height: 0;
    padding: 0 12px 24px;
    overflow-y: auto;
    -webkit-overflow-scrolling: touch;
    overscroll-behavior: none;
  }

  /* 页面自身撑高、滚动交给 main：否则 flex 会把子项压到视口高度，
     超出部分被裁掉而且滚不到（积分明细页列表就是这种情形）。 */
  main > * {
    flex-shrink: 0;
  }

  .with-tabbar {
    padding-bottom: calc(102px + env(safe-area-inset-bottom));
  }

  .tabbar {
    position: fixed;
    left: 50%;
    right: auto;
    bottom: calc(env(safe-area-inset-bottom) - 8px);
    transform: translateX(-50%);
    z-index: 120;
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    width: min(360px, calc(100% - 48px));
    padding: 6px;
    border-radius: 28px;
    background: linear-gradient(160deg, rgba(255, 255, 255, 0.1), rgba(255, 255, 255, 0.03));
    -webkit-backdrop-filter: blur(40px) saturate(220%);
    backdrop-filter: blur(40px) saturate(220%);
    border: 1px solid rgba(255, 255, 255, 0.55);
    box-shadow:
      0 8px 26px rgba(20, 24, 31, 0.1),
      inset 0 1px 1px rgba(255, 255, 255, 0.45);
    user-select: none;
  }

  .tab-pill {
    position: absolute;
    top: 6px;
    bottom: 6px;
    left: 6px;
    width: calc((100% - 12px) / 3);
    border-radius: 999px;
    background: rgba(47, 111, 237, 0.14);
    transition: transform 0.3s cubic-bezier(0.32, 0.72, 0, 1);
    pointer-events: none;
  }

  .tab {
    position: relative;
    z-index: 1;
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 0;
    padding: 10px 0;
    border: 0;
    border-radius: 999px;
    background: transparent;
    color: var(--muted);
    font-size: 0;
    line-height: 1;
    cursor: pointer;
    transition:
      color 0.15s ease,
      background 0.15s ease;
  }

  .tab:active {
    background: rgba(120, 125, 135, 0.12);
  }

  .tab.active {
    color: var(--accent);
  }

  .tab svg {
    display: block;
    width: 26px;
    height: 26px;
  }

  .ios-tabs .banner,
  .ios-tabs .toast {
    bottom: calc(110px + env(safe-area-inset-bottom));
  }
}
</style>
