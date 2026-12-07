// 前端访问 Rust 命令的唯一入口；不在组件里直接写 invoke 名称。

import { invoke } from "@tauri-apps/api/core";

export type Origin = "browser_auth" | "local_import";

export interface Account {
  uid: string;
  nickname: string;
  uin?: string | null;
  domain: string;
  provider: string;
  enabled: boolean;
  note?: string | null;
  origin: Origin;
  created_at: number;
  last_refresh_at?: number | null;
  token_expires_at?: number | null;
  refresh_expires_at?: number | null;
}

export interface AccountView extends Account {
  has_credential: boolean;
}

export interface StartAuth {
  state: string;
  auth_url: string;
  created_at: number;
  resumed: boolean;
  opened: boolean;
}

export type AuthProgress =
  | { status: "idle" }
  | { status: "pending"; http_status: number; code: number | null }
  | { status: "done"; account: Account }
  | { status: "expired" }
  | { status: "failed"; http_status: number; message: string };

export interface CommandError {
  kind: string;
  message: string;
}

export interface CheckinView {
  active: boolean;
  checkedIn: boolean;
  dailyCredit: number;
  todayCredit: number;
  totalCredits: number;
  activityName: string;
  startTime: string;
  endTime: string;
  httpStatus: number;
  remainingCredits?: number | null;
}

export type ClaimOutcome =
  | "success"
  | "already"
  | "inactive"
  | "auth_expired"
  | "rate_limited"
  | "failed";

export interface ClaimResult {
  outcome: ClaimOutcome;
  credit: number;
  message: string;
  httpStatus: number;
}


export interface TravelPhoto {
  url: string;
  title: string;
}

export interface TravelPlace {
  id: number;
  code: string;
  name: string;
  description: string;
  cover_url: string;
  duration_hours_min: number;
  duration_hours_max: number;
  reward_credit_min: number;
  reward_credit_max: number;
  preview_photos: TravelPhoto[];
  traveling_photos: TravelPhoto[];
}

export interface TravelBuddy {
  instance_id: number;
  name: string;
  personality: string;
  rarity: string;
  soul_desc: string;
  base_static_url: string;
  base_animated_url: string;
  full_animated_url: string;
  thumbnail_url: string;
}

export interface TravelStatus {
  state: string;
  buddy_id: number;
  record_id: number;
  location: TravelPlace | null;
  depart_at: number;
  arrive_at: number;
  server_now: number;
  letter: unknown;
  use_deeplink: string;
  daily_limit_reached: boolean;
  duration_hours: number;
  reward_credit: number;
}

export interface TravelConfig {
  locations: TravelPlace[];
  intro_slogans: string[];
  server_now: number;
}

export interface TravelRecord {
  id: number;
  location: TravelPlace | null;
  depart_at: number;
  arrive_at: number;
  reward_credit: number;
  use_deeplink: string;
  letter: unknown;
}

export interface TravelOverview {
  buddy: TravelBuddy | null;
  status: TravelStatus;
  config: TravelConfig;
  records: TravelRecord[];
}

export interface TravelDepartResult {
  uid: string;
  nickname: string;
  outcome: "departed" | "skipped" | "failed";
  location: string;
  arriveAt: number;
  rewardCredit: number;
  claimedCredit: number;
  message: string;
}

export interface TravelClaim {
  credit: number;
  message: string;
  data: unknown;
}

export interface ScheduleStatus {
  installed: boolean;
  plistPath: string;
  program: string;
  triggers: string[];
}

export interface SignLogEntry {
  provider: string;
  uid: string;
  nickname: string;
  outcome:
    | "success"
    | "already"
    | "inactive"
    | "auth_expired"
    | "rate_limited"
    | "network_error"
    | "failed";
  credit: number;
  message: string;
  at: number;
}

export type CheckinState =
  | { state: "disabled" }
  | { state: "loading" }
  | { state: "ready"; view: CheckinView }
  | { state: "auth"; message: string }
  | { state: "error"; message: string };

export interface CreditExpiry {
  title: string;
  expireAt: number;
  /** 到期会失效的积分；供应商没给数量时为空。 */
  amount?: number | null;
}

export interface CreditDetail {
  provider: string;
  uid: string;
  nickname: string;
  remaining?: number | null;
  expiring: CreditExpiry[];
  error?: string | null;
}

export const api = {
  listAccounts: () => invoke<AccountView[]>("list_accounts"),
  pendingAuth: () => invoke<StartAuth | null>("pending_auth"),
  beginAddAccount: (
    expectedUid: string | null = null,
    provider = "workbuddy",
    switchAccount = false,
  ) =>
    invoke<StartAuth>("begin_add_account", {
      provider,
      expectedUid,
      switchAccount,
    }),
  addDoubaoAccount: (cookie: string) =>
    invoke<AccountView>("add_doubao_account", { cookie }),
  openDoubaoLogin: () => invoke<void>("open_doubao_login"),
  closeDoubaoLogin: () => invoke<void>("close_doubao_login"),
  closeDoubaoLoginAndBack: () => invoke<void>("close_doubao_login_and_back"),
  pollAddAccount: (provider = "workbuddy") =>
    invoke<AuthProgress>("poll_add_account", { provider }),
  cancelAddAccount: (provider = "workbuddy") =>
    invoke<void>("cancel_add_account", { provider }),
  openPendingAuth: (provider = "workbuddy") =>
    invoke<void>("open_pending_auth", { provider }),
  isIos: () => invoke<boolean>("is_ios"),
  deleteAccount: (uid: string) => invoke<void>("delete_account", { uid }),
  setAccountEnabled: (uid: string, enabled: boolean) =>
    invoke<void>("set_account_enabled", { uid, enabled }),
  setAccountNote: (uid: string, note: string | null) =>
    invoke<void>("set_account_note", { uid, note }),
  checkinStatus: (uid: string) => invoke<CheckinView>("checkin_status", { uid }),
  claimCheckin: (uid: string) => invoke<ClaimResult>("claim_checkin", { uid }),
  workbuddyTravelOverview: (uid: string) =>
    invoke<TravelOverview>("workbuddy_travel_overview", { uid }),
  workbuddyTravelDepart: (uid: string, locationId: number) =>
    invoke<TravelStatus>("workbuddy_travel_depart", { uid, locationId }),
  workbuddyTravelClaim: (uid: string) =>
    invoke<TravelClaim>("workbuddy_travel_claim", { uid }),
  workbuddyTravelDepartAll: () =>
    invoke<TravelDepartResult[]>("workbuddy_travel_depart_all"),
  claimAll: () => invoke<SignLogEntry[]>("claim_all"),
  creditsOverview: () => invoke<CreditDetail[]>("credits_overview"),
  scheduleStatus: () => invoke<ScheduleStatus>("schedule_status"),
  installSchedule: () => invoke<ScheduleStatus>("install_schedule"),
  uninstallSchedule: () => invoke<ScheduleStatus>("uninstall_schedule"),
  listSignLogs: (limit = 100) => invoke<SignLogEntry[]>("list_sign_logs", { limit }),
  openSettings: () => invoke<void>("open_settings"),
};

export function errorKind(err: unknown): string {
  if (err && typeof err === "object" && "kind" in err) {
    return String((err as CommandError).kind);
  }
  return "error";
}

export function errorMessage(err: unknown): string {
  if (typeof err === "string") return err;
  if (err && typeof err === "object" && "message" in err) {
    return String((err as CommandError).message);
  }
  return String(err);
}