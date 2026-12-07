<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { api, type CreditDetail } from "../api";

const emit = defineEmits<{
  (e: "close"): void;
}>();

const props = defineProps<{
  // 桌面端用 close 按钮返回列表页；iOS 二级页也用返回按钮。
  desktop?: boolean;
  // 只显示某个供应商（iOS 从数据页的供应商卡片进入时传入）。
  provider?: string;
}>();

const details = ref<CreditDetail[]>([]);
const loading = ref(false);
const loadError = ref<string | null>(null);

async function load() {
  if (loading.value) return;
  loading.value = true;
  loadError.value = null;
  try {
    details.value = await api.creditsOverview();
  } catch (err) {
    loadError.value = err instanceof Error ? err.message : String(err);
  } finally {
    loading.value = false;
  }
}

onMounted(load);

const PROVIDER_NAMES: Record<string, string> = {
  workbuddy: "WorkBuddy",
  codearts: "CodeArts",
  doubao: "豆包",
  raccoon: "商汤小浣熊",
};

function providerName(provider: string): string {
  return PROVIDER_NAMES[provider] ?? provider;
}

function accountKey(detail: CreditDetail): string {
  return `${detail.provider}:${detail.uid}`;
}

function formatNumber(value: number): string {
  return Number.isInteger(value) ? String(value) : value.toFixed(2);
}

/// 当前页面里的账号（iOS 只显示进入时的那个供应商）。
const accounts = computed<CreditDetail[]>(() => {
  if (!props.provider) return details.value;
  return details.value.filter((detail) => detail.provider === props.provider);
});

/// 选中账号；默认是该供应商的第一个账号，刷新后仍保持用户的选择。
const pickedKey = ref<string | null>(null);

const current = computed<CreditDetail | null>(() => {
  if (accounts.value.length === 0) return null;
  const picked = accounts.value.find((item) => accountKey(item) === pickedKey.value);
  return picked ?? accounts.value[0];
});

function pickFromSelect(event: Event) {
  pickedKey.value = (event.target as HTMLSelectElement).value;
}

function accountLabel(detail: CreditDetail): string {
  const name = detail.nickname || "未命名账号";
  // 桌面端跨供应商混排，补上供应商名才认得出是哪个号。
  return props.provider ? name : `${providerName(detail.provider)} · ${name}`;
}

function formatDate(ms: number): string {
  const date = new Date(ms);
  const month = date.getMonth() + 1;
  const day = date.getDate();
  const hours = String(date.getHours()).padStart(2, "0");
  const minutes = String(date.getMinutes()).padStart(2, "0");
  return `${month}月${day}日 ${hours}:${minutes}`;
}

function daysLeft(ms: number): number {
  return Math.ceil((ms - Date.now()) / 86_400_000);
}

/// 7 天内到期用醒目色提醒。
function expiryClass(ms: number): string {
  const left = daysLeft(ms);
  if (left <= 3) return "urgent";
  if (left <= 7) return "soon";
  return "";
}
</script>

<template>
  <section class="panel">
    <header class="bar">
      <button
        v-if="props.provider"
        class="icon-btn back"
        title="返回"
        aria-label="返回"
        @click="emit('close')"
      >
        <svg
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
          <polyline points="15 18 9 12 15 6" />
        </svg>
      </button>
      <div class="bar-title">
        <h1>积分明细</h1>
      </div>
      <div class="bar-actions">
        <button
          class="icon-btn"
          :class="{ spinning: loading }"
          :disabled="loading"
          title="刷新积分明细"
          aria-label="刷新"
          @click="load"
        >
          <svg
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
            <polyline points="23 4 23 10 17 10" />
            <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" />
          </svg>
        </button>
        <button v-if="props.desktop" class="icon-btn" title="返回" aria-label="返回" @click="emit('close')">
          <svg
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
            <polyline points="15 18 9 12 15 6" />
          </svg>
        </button>
      </div>
    </header>

    <div v-if="loadError" class="error">{{ loadError }}</div>


    <template v-if="current">
      <div class="summary">
        <div class="summary-left">
          <!-- 账号切换：默认选中该供应商的第一个账号 -->
          <label v-if="accounts.length > 1" class="account-select">
            <select
              :value="accountKey(current)"
              aria-label="选择账号"
              @change="pickFromSelect"
            >
              <option v-for="detail in accounts" :key="accountKey(detail)" :value="accountKey(detail)">
                {{ accountLabel(detail) }}
              </option>
            </select>
            <span class="account-name">{{ accountLabel(current) }}</span>
            <svg
              class="account-caret"
              viewBox="0 0 24 24"
              width="13"
              height="13"
              fill="none"
              stroke="currentColor"
              stroke-width="2.2"
              stroke-linecap="round"
              stroke-linejoin="round"
              aria-hidden="true"
            >
              <polyline points="6 9 12 15 18 9" />
            </svg>
          </label>
          <span v-else class="account-name static">{{ accountLabel(current) }}</span>
        </div>
        <strong class="summary-value">
          {{ typeof current.remaining === "number" ? formatNumber(current.remaining) : "—" }}
        </strong>
      </div>

      <div v-if="current.error" class="error">{{ current.error }}</div>

      <div v-else-if="current.expiring.length > 0" class="rows">
        <div
          v-for="(entry, index) in current.expiring"
          :key="index"
          class="row"
          :class="expiryClass(entry.expireAt)"
        >
          <div class="row-main">
            <span class="row-title">{{ entry.title }}</span>
            <span class="row-when">
              {{ formatDate(entry.expireAt) }} · {{ daysLeft(entry.expireAt) }} 天后到期
            </span>
          </div>
          <span v-if="entry.amount != null" class="row-amount">
            +{{ formatNumber(entry.amount) }}
          </span>
        </div>
      </div>

      <div v-else class="empty">该账号暂不提供到期明细</div>
    </template>

    <div v-else-if="loading" class="empty">正在查询积分…</div>
    <div v-else class="empty">还没有账号</div>
  </section>
</template>

<style scoped>
.panel {
  display: flex;
  flex-direction: column;
  min-height: 100%;
}

.bar {
  position: relative;
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 14px;
  margin-bottom: 14px;
  min-height: 34px;
}

.bar-title {
  position: absolute;
  left: 0;
  right: 0;
  text-align: center;
  pointer-events: none;
}

.icon-btn.back {
  flex: none;
  margin-right: 2px;
  z-index: 1;
}

.bar h1 {
  margin: 0;
  font-size: 18px;
  font-weight: 600;
}

.bar-actions {
  display: flex;
  gap: 8px;
}

.icon-btn {
  width: 34px;
  height: 34px;
  display: grid;
  place-items: center;
  border: 1px solid var(--line);
  border-radius: 9px;
  background: var(--surface, var(--panel));
  color: var(--muted);
  cursor: pointer;
}

.icon-btn:disabled {
  cursor: default;
  opacity: 0.7;
}

.icon-btn.spinning svg {
  animation: spin 0.9s linear infinite;
}

@keyframes spin {
  to {
    transform: rotate(360deg);
  }
}

/* 余额 + 账号下拉 */
.summary {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  padding: 14px 16px;
  margin-bottom: 10px;
  border: 1px solid var(--line);
  border-radius: 16px;
  background: var(--panel);
}

.summary-left {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}

.account-select {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 4px;
  max-width: 100%;
  color: var(--text);
  cursor: pointer;
}

/* 原生 select 铺满整块并透明，点击时唤起系统选择器 */
.account-select select {
  position: absolute;
  inset: 0;
  width: 100%;
  height: 100%;
  border: 0;
  padding: 0;
  opacity: 0;
  appearance: none;
  /* iOS 上小于 16px 会触发页面缩放 */
  font-size: 16px;
  cursor: pointer;
}

.account-name {
  font-size: 15px;
  font-weight: 600;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.account-name.static {
  cursor: default;
}

.account-caret {
  flex: none;
  color: var(--muted);
}

.summary-value {
  font-size: 26px;
  font-weight: 700;
  letter-spacing: -0.02em;
  font-variant-numeric: tabular-nums;
}

/* 到期列表 */
.rows {
  border: 1px solid var(--line);
  border-radius: 16px;
  background: var(--panel);
  overflow: hidden;
}

.row {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 11px 14px;
}

.row + .row {
  border-top: 1px solid var(--line);
}

.row-main {
  display: flex;
  flex-direction: column;
  gap: 3px;
  min-width: 0;
  flex: 1;
}

.row-title {
  font-size: 13.5px;
  line-height: 1.35;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.row-when {
  font-size: 11.5px;
  color: var(--muted);
  font-variant-numeric: tabular-nums;
}

.row-amount {
  flex: none;
  font-size: 14px;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}

.row.soon .row-when {
  color: #9a6a16;
  font-weight: 600;
}

.row.urgent .row-when {
  color: #d0454c;
  font-weight: 600;
}

.error {
  margin-bottom: 12px;
  padding: 10px 14px;
  border-radius: 10px;
  background: rgba(208, 69, 76, 0.08);
  color: #d0454c;
  font-size: 12.5px;
}

.empty {
  margin: auto;
  padding: 48px 24px;
  color: var(--muted);
  font-size: 13px;
  text-align: center;
}
</style>
