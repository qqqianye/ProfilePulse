export type HidReportType = 'output' | 'feature';
export type MatchType = 'processName' | 'fullPath';
export type SwitchStatus =
  | 'applied'
  | 'skippedIdempotent'
  | 'pendingSleep'
  | 'wakeRetried'
  | 'failed';

export type SnifferPhase =
  | 'idle'
  | 'samplingBaseline'
  | 'waitingForAction'
  | 'capturingWindow'
  | 'completed';

export type StabilityVerdict = 'staticPerfect' | 'dynamicMismatch';

export type WindowsServiceStatus =
  | 'notInstalled'
  | 'stopped'
  | 'running'
  | 'unsupported'
  | 'unknown';

export interface Settings {
  fallbackDebounceMs: number;
  ignoredProcesses: string[];
  conflictingProcesses: string[];
  autostart: boolean;
  startMinimized: boolean;
  conflictWarningEnabled: boolean;
}

export interface HidMatcher {
  transport: string;
  vid: string;
  pid: string;
  usagePage: string;
  usage: string;
}

export interface HidPacket {
  type: HidReportType;
  reportId: string;
  hex: string;
  delayMs: number;
}

export interface DeviceConfig {
  deviceId: string;
  name: string;
  matchers: HidMatcher[];
  actions: Record<string, HidPacket[]>;
}

export interface RuleBinding {
  deviceId: string;
  actionId: string;
}

export interface AppRule {
  id: string;
  name: string;
  matchType: MatchType;
  pattern: string;
  extraPatterns?: string[];
  windowTitleContains?: string;
  enabled: boolean;
  bindings: RuleBinding[];
}

export interface AppConfig {
  schemaVersion: number;
  settings: Settings;
  devices: DeviceConfig[];
  rules: AppRule[];
  defaultBindings: RuleBinding[];
}

export interface ForegroundApp {
  pid: number;
  processName: string;
  exePath: string;
  windowTitle: string | null;
  timestampMs: number;
  isTransient?: boolean;
}

export interface DeviceRuntimeState {
  deviceId: string;
  desiredAction: string | null;
  actualAction: string | null;
  pendingAction: string | null;
  lastTransport: string | null;
  lastError: string | null;
}

export interface SwitchLogEntry {
  id: number;
  timestamp: string;
  processName: string;
  ruleName: string;
  deviceId: string;
  actionId: string;
  status: SwitchStatus;
  latencyMs: number;
  detail: string | null;
}

export interface ConflictingDriverInfo {
  processName: string;
  displayName: string;
  hint: string;
}

export interface RuntimeSnapshot {
  paused: boolean;
  wakeMonitorActive: boolean;
  currentApp: ForegroundApp | null;
  activeRuleName: string;
  activeRuleId: string | null;
  isDefaultProfile: boolean;
  lockedRuleId: string | null;
  lockedRuleName: string | null;
  deviceStates: DeviceRuntimeState[];
  logs: SwitchLogEntry[];
  conflictingDrivers: ConflictingDriverInfo[];
}

export interface RunningAppInfo {
  pid: number;
  processName: string;
  exePath: string;
  windowTitle: string;
}

export interface ConnectedHidDevice {
  vid: string;
  pid: string;
  usagePage: string;
  usage: string;
  productName: string;
  manufacturer: string;
  path: string;
}

export interface RecordedSequence {
  vendorId: string;
  productId: string;
  productName: string;
  usagePage: string;
  usage: string;
  packets: HidPacket[];
  filteredNoiseCount: number;
  flashWearWarning: boolean;
}

export interface PacketByteDiff {
  packetIndex: number;
  firstHex: string;
  secondHex: string;
  changedByteOffsets: number[];
}

export interface StabilityDiffResult {
  verdict: StabilityVerdict;
  message: string;
  packetCountFirst: number;
  packetCountSecond: number;
  diffs: PacketByteDiff[];
}

export interface RecentRawPacket {
  vendorId: string;
  productId: string;
  productName: string;
  usagePage: string;
  usage: string;
  reportType: HidReportType;
  reportId: string;
  hex: string;
  ts: number;
}

export interface SnifferStatusSnapshot {
  phase: SnifferPhase;
  bridgeConnected: boolean;
  webHidAvailable: boolean;
  baselineNoiseCount: number;
  capturedCount: number;
  totalSeenPackets: number;
  recentPackets: RecentRawPacket[];
  result: RecordedSequence | null;
  verifyDiff: StabilityDiffResult | null;
}

export type DefaultProcessListKind = 'ignored' | 'conflicting';

export interface MergeDefaultsResult {
  config: AppConfig;
  addedCount: number;
}

export type NavTab = 'dashboard' | 'devices' | 'rules' | 'settings' | 'about';
