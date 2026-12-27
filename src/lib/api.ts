import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import type {
  AppConfig,
  AppRule,
  ConflictingDriverInfo,
  ConnectedHidDevice,
  DefaultProcessListKind,
  DeviceConfig,
  HidPacket,
  MergeDefaultsResult,
  RuleBinding,
  RunningAppInfo,
  RuntimeSnapshot,
  Settings,
  SnifferStatusSnapshot,
  WindowsServiceStatus,
} from '../types';

export const api = {
  getRuntimeSnapshot: () => invoke<RuntimeSnapshot>('get_runtime_snapshot'),
  getConfig: () => invoke<AppConfig>('get_config'),
  setPaused: (paused: boolean) => invoke<RuntimeSnapshot>('set_paused', { paused }),
  setLockedRule: (ruleId: string | null) =>
    invoke<RuntimeSnapshot>('set_locked_rule', { ruleId }),
  quitApp: () => invoke<void>('quit_app'),
  clearLogs: () => invoke<void>('clear_logs'),
  getLogFilePath: () => invoke<string>('get_log_file_path'),
  exportLogsToPath: (destPath: string) =>
    invoke<string>('export_logs_to_path', { destPath }),

  getWindowsServiceStatus: () =>
    invoke<WindowsServiceStatus>('get_windows_service_status'),
  installWindowsService: () => invoke<string>('install_windows_service'),
  uninstallWindowsService: () => invoke<string>('uninstall_windows_service'),

  upsertDevice: (device: DeviceConfig) => invoke<AppConfig>('upsert_device', { device }),
  deleteDevice: (deviceId: string) => invoke<AppConfig>('delete_device', { deviceId }),

  upsertRule: (rule: AppRule) => invoke<AppConfig>('upsert_rule', { rule }),
  deleteRule: (ruleId: string) => invoke<AppConfig>('delete_rule', { ruleId }),
  updateDefaultBindings: (bindings: RuleBinding[]) =>
    invoke<AppConfig>('update_default_bindings', { bindings }),

  updateSettings: (settings: Settings) => invoke<AppConfig>('update_settings', { settings }),
  mergeDefaultProcesses: (kind: DefaultProcessListKind) =>
    invoke<MergeDefaultsResult>('merge_default_processes', { kind }),
  exportConfigJson: () => invoke<string>('export_config_json'),
  importConfigJson: (rawJson: string) => invoke<AppConfig>('import_config_json', { rawJson }),

  listRunningApps: () => invoke<RunningAppInfo[]>('list_running_apps'),
  listConnectedHidDevices: () => invoke<ConnectedHidDevice[]>('list_connected_hid_devices'),
  detectConflictingDrivers: () => invoke<ConflictingDriverInfo[]>('detect_conflicting_drivers'),
  getConfigDirPath: () => invoke<string>('get_config_dir_path'),
  openConfigDirectory: () => invoke<void>('open_config_directory'),

  testDeviceAction: (deviceId: string, actionId: string) =>
    invoke<string>('test_device_action', { deviceId, actionId }),
  testRawPackets: (params: {
    vid: string;
    pid: string;
    usagePage: string;
    usage: string;
    packets: HidPacket[];
  }) => invoke<string>('test_raw_packets', params),

  openSnifferBrowser: (url: string) => invoke<void>('open_sniffer_browser', { url }),
  closeSnifferBrowser: () => invoke<boolean>('close_sniffer_browser'),
  isSnifferBrowserOpen: () => invoke<boolean>('is_sniffer_browser_open'),
  snifferStartRecording: (isVerificationPass: boolean) =>
    invoke<SnifferStatusSnapshot>('sniffer_start_recording', { isVerificationPass }),
  snifferReset: () => invoke<SnifferStatusSnapshot>('sniffer_reset'),
  snifferGetStatus: () => invoke<SnifferStatusSnapshot>('sniffer_get_status'),
  snifferSelectRecentPacket: (index: number) =>
    invoke<SnifferStatusSnapshot>('sniffer_select_recent_packet', { index }),

  onRuntimeUpdated: (cb: () => void): Promise<UnlistenFn> => listen('runtime-updated', cb),
  onSnifferUpdated: (cb: () => void): Promise<UnlistenFn> => listen('sniffer-updated', cb),
};
