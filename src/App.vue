<script setup lang="ts">
import { onMounted, ref } from "vue";
import {
  api,
  errorMessage,
  type Account,
  type AccountView,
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
let toastTimer: number | undefined;

onMounted(async () => {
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

async function refresh(initial = false) {
  if (initial) loading.value = true;
  try {
    accounts.value = await api.listAccounts();
    error.value = "";
  } catch (err) {
    error.value = errorMessage(err);
  } finally {
    loading.value = false;
  }
}

function flash(message: string) {
  toast.value = message;
  if (toastTimer !== undefined) window.clearTimeout(toastTimer);
  toastTimer = window.setTimeout(() => (toast.value = ""), 2200);
}

function openAdd() {
  expectedUid.value = null;
  initialAuth.value = null;
  error.value = "";
  showAdd.value = true;
}

function reauth(uid: string) {
  expectedUid.value = uid;
  initialAuth.value = null;
  error.value = "";
  showAdd.value = true;
}

async function onAdded(account: Account, resumed: boolean) {
  showAdd.value = false;
  initialAuth.value = null;
  expectedUid.value = null;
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
    await refresh();
    flash("已删除，Keychain 凭证同时清除");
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
          <span>WorkBuddy 多账号签到</span>
        </div>
      </div>
      <div class="stage">M1 · 账号管理</div>
    </header>

    <main>
      <div v-if="loading" class="loading">正在读取本地账号…</div>
      <AccountList
        v-else
        :accounts="accounts"
        @add="openAdd"
        @reauth="reauth"
        @toggle="toggle"
        @remove="remove"
        @note="saveNote"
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