<script setup lang="ts">
import { computed } from "vue";
import type { AccountView, CheckinState } from "../api";
import workbuddyIcon from "../assets/workbuddy.png";
import codeartsIcon from "../assets/codearts.png";
import doubaoIcon from "../assets/doubao.png";
import raccoonIcon from "../assets/raccoon.png";

const props = defineProps<{
  accounts: AccountView[];
  statuses: Record<string, CheckinState>;
}>();

const PROVIDER_ORDER = ["workbuddy", "codearts", "doubao", "raccoon"];
const PROVIDER_NAMES: Record<string, string> = {
  workbuddy: "WorkBuddy",
  codearts: "CodeArts",
  doubao: "豆包",
  raccoon: "商汤小浣熊",
};
const PROVIDER_ICONS: Record<string, string> = {
  workbuddy: workbuddyIcon,
  codearts: codeartsIcon,
  doubao: doubaoIcon,
  raccoon: raccoonIcon,
};

function providerName(provider: string) {
  return PROVIDER_NAMES[provider] ?? provider;
}

function providerIcon(provider: string) {
  return PROVIDER_ICONS[provider] ?? "";
}

function formatCredits(value: number) {
  const rounded = Math.round(value * 100) / 100;
  return Number.isInteger(rounded)
    ? String(rounded)
    : rounded.toFixed(2).replace(/0$/, "");
}

const enabled = computed(() => props.accounts.filter((account) => account.enabled));

const checked = computed(
  () =>
    enabled.value.filter((account) => {
      const status = props.statuses[account.uid];
      return status?.state === "ready" && status.view.checkedIn;
    }).length,
);

const authIssues = computed(
  () =>
    enabled.value.filter((account) => props.statuses[account.uid]?.state === "auth")
      .length,
);

const earnedToday = computed(() => {
  let sum = 0;
  for (const account of props.accounts) {
    const status = props.statuses[account.uid];
    if (status?.state === "ready" && status.view.checkedIn) {
      sum += status.view.todayCredit ?? 0;
    }
  }
  return sum;
});

const remainingTotal = computed(() => {
  let sum = 0;
  for (const account of props.accounts) {
    const status = props.statuses[account.uid];
    if (status?.state === "ready" && typeof status.view.remainingCredits === "number") {
      sum += status.view.remainingCredits;
    }
  }
  return sum;
});

const providers = computed(() =>
  PROVIDER_ORDER.map((provider) => {
    const list = props.accounts.filter((account) => account.provider === provider);
    let remaining = 0;
    let earned = 0;
    for (const account of list) {
      const status = props.statuses[account.uid];
      if (status?.state === "ready") {
        if (typeof status.view.remainingCredits === "number") {
          remaining += status.view.remainingCredits;
        }
        if (status.view.checkedIn) earned += status.view.todayCredit ?? 0;
      }
    }
    return {
      provider,
      name: providerName(provider),
      icon: providerIcon(provider),
      count: list.length,
      checked: list.filter((account) => {
        const status = props.statuses[account.uid];
        return status?.state === "ready" && status.view.checkedIn;
      }).length,
      remaining,
      earned,
    };
  }).filter((provider) => provider.count > 0),
);
</script>

<template>
  <section class="stats">
    <h1>数据</h1>
    <p class="sub">今日签到与账号积分概览，仅统计本机账号。</p>

    <div class="metrics">
      <div class="metric">
        <strong>{{ checked }}<small>/{{ enabled.length }}</small></strong>
        <span>今日已签</span>
      </div>
      <div class="metric">
        <strong>{{ earnedToday }}</strong>
        <span>今日积分</span>
      </div>
      <div class="metric">
        <strong>{{ formatCredits(remainingTotal) }}</strong>
        <span>剩余积分</span>
      </div>
      <div class="metric" :class="{ warn: authIssues > 0 }">
        <strong>{{ authIssues }}</strong>
        <span>需重新授权</span>
      </div>
    </div>

    <h2>按供应商</h2>
    <div class="providers">
      <article v-for="provider in providers" :key="provider.provider" class="provider">
        <img :src="provider.icon" :alt="provider.name" />
        <div class="provider-main">
          <strong>{{ provider.name }}</strong>
          <span>{{ provider.checked }}/{{ provider.count }} 已签到 · 今日 +{{ provider.earned }}</span>
        </div>
        <div class="provider-credit">
          <strong>{{ formatCredits(provider.remaining) }}</strong>
          <span>剩余</span>
        </div>
      </article>
    </div>
  </section>
</template>

<style scoped>
.stats {
  display: flex;
  flex-direction: column;
  gap: 14px;
  padding: 4px 2px 0;
}

h1 {
  margin: 0;
  font-size: 26px;
  letter-spacing: -0.02em;
}

.sub {
  margin: -8px 0 0;
  color: var(--muted);
  font-size: 12px;
  line-height: 1.5;
}

.metrics {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: 10px;
}

.metric {
  display: flex;
  flex-direction: column;
  gap: 3px;
  padding: 14px;
  border: 1px solid var(--line);
  border-radius: 16px;
  background: var(--panel);
}

.metric strong {
  font-size: 24px;
  font-variant-numeric: tabular-nums;
  letter-spacing: -0.02em;
}

.metric strong small {
  font-size: 14px;
  color: var(--muted);
  font-weight: 500;
}

.metric span {
  font-size: 11.5px;
  color: var(--muted);
}

.metric.warn strong {
  color: #d0454c;
}

h2 {
  margin: 6px 0 0;
  font-size: 13px;
  color: var(--muted);
  font-weight: 600;
}

.providers {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.provider {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 12px 14px;
  border: 1px solid var(--line);
  border-radius: 16px;
  background: var(--panel);
}

.provider img {
  width: 38px;
  height: 38px;
  border-radius: 10px;
  object-fit: cover;
  flex: none;
}

.provider-main {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  flex: 1;
}

.provider-main strong {
  font-size: 14px;
}

.provider-main span {
  font-size: 11.5px;
  color: var(--muted);
}

.provider-credit {
  display: flex;
  flex-direction: column;
  align-items: flex-end;
  gap: 1px;
}

.provider-credit strong {
  font-size: 17px;
  font-variant-numeric: tabular-nums;
}

.provider-credit span {
  font-size: 10.5px;
  color: var(--muted);
}
</style>