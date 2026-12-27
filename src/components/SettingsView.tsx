import React, { useEffect, useState } from 'react';
import {
  AlertTriangle,
  Download,
  FolderOpen,
  Plus,
  RefreshCw,
  RotateCcw,
  Server,
  ShieldCheck,
  X,
} from 'lucide-react';
import { api } from '../lib/api';
import type {
  AppConfig,
  ConflictingDriverInfo,
  Settings,
  WindowsServiceStatus,
} from '../types';

interface SettingsViewProps {
  config: AppConfig;
  conflicts: ConflictingDriverInfo[];
  onConfigChange: (cfg: AppConfig) => void;
  onExportLogs: () => void;
  onToast: (msg: string, isError?: boolean) => void;
}

const DEFAULT_IGNORED_PROCESSES = [
  'explorer.exe',
  'ShellExperienceHost.exe',
  'ShellHost.exe',
  'SearchHost.exe',
  'StartMenuExperienceHost.exe',
  'LockApp.exe',
  'Taskmgr.exe',
  'dwm.exe',
  'TabTip.exe',
  'TextInputHost.exe',
  'NVIDIAShare.exe',
  'NVIDIANotification.exe',
  'GameBar.exe',
  'DiscordOverlayHelper.exe',
  'DiscordOverlayHelper64.exe',
  'OverwolfOverlayHelper.exe',
  'OverwolfBrowser.exe',
  'RadeonSoftware.exe',
];

const DEFAULT_CONFLICTING_PROCESSES = [
  'lghub_agent.exe',
  'RazerSynapse.exe',
  'SynapseService.exe',
  'iCUE.exe',
  'SteelSeriesGG.exe',
  'ArmouryCrate.exe',
];

const SERVICE_STATUS_LABEL: Record<WindowsServiceStatus, { text: string; cls: string }> = {
  running: { text: '运行中', cls: 'bg-emerald-50 text-emerald-700 ring-emerald-200' },
  stopped: { text: '已安装（未运行）', cls: 'bg-amber-50 text-amber-700 ring-amber-200' },
  notInstalled: { text: '未注册', cls: 'bg-slate-100 text-slate-600 ring-slate-200' },
  unsupported: { text: '仅支持 Windows', cls: 'bg-slate-100 text-slate-500 ring-slate-200' },
  unknown: { text: '状态未知', cls: 'bg-slate-100 text-slate-500 ring-slate-200' },
};

export const SettingsView: React.FC<SettingsViewProps> = ({
  config,
  conflicts,
  onConfigChange,
  onExportLogs,
  onToast,
}) => {
  const [draft, setDraft] = useState<Settings>(config.settings);
  const [newIgnore, setNewIgnore] = useState('');
  const [newConflict, setNewConflict] = useState('');
  const [configDir, setConfigDir] = useState('');
  const [serviceStatus, setServiceStatus] = useState<WindowsServiceStatus>('notInstalled');
  const [serviceBusy, setServiceBusy] = useState(false);

  useEffect(() => {
    setDraft(config.settings);
  }, [config.settings]);

  const refreshServiceStatus = async () => {
    try {
      const s = await api.getWindowsServiceStatus();
      setServiceStatus(s);
    } catch {
      setServiceStatus('unknown');
    }
  };

  useEffect(() => {
    api.getConfigDirPath().then(setConfigDir).catch(() => {});
    refreshServiceStatus();
  }, []);

  const persist = async (next: Settings, customToast?: string) => {
    setDraft(next);
    try {
      const cfg = await api.updateSettings(next);
      onConfigChange(cfg);
      onToast(customToast ?? '设置已保存');
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleAddIgnore = () => {
    const val = newIgnore.trim();
    if (!val) return;
    if (draft.ignoredProcesses.some((p) => p.toLowerCase() === val.toLowerCase())) {
      setNewIgnore('');
      return;
    }
    const next = { ...draft, ignoredProcesses: [...draft.ignoredProcesses, val] };
    setNewIgnore('');
    persist(next);
  };

  const handleRemoveIgnore = (proc: string) => {
    persist({
      ...draft,
      ignoredProcesses: draft.ignoredProcesses.filter((p) => p !== proc),
    });
  };

  const handleMergeDefaultIgnored = () => {
    const missing = DEFAULT_IGNORED_PROCESSES.filter(
      (item) => !draft.ignoredProcesses.some((p) => p.toLowerCase() === item.toLowerCase())
    );
    if (missing.length === 0) {
      onToast('已包含全部默认忽略进程');
      return;
    }
    persist(
      { ...draft, ignoredProcesses: [...draft.ignoredProcesses, ...missing] },
      `已补充 ${missing.length} 个默认忽略进程`
    );
  };

  const handleAddConflict = () => {
    const val = newConflict.trim();
    if (!val) return;
    if (draft.conflictingProcesses.some((p) => p.toLowerCase() === val.toLowerCase())) {
      setNewConflict('');
      return;
    }
    const next = { ...draft, conflictingProcesses: [...draft.conflictingProcesses, val] };
    setNewConflict('');
    persist(next);
  };

  const handleRemoveConflict = (proc: string) => {
    persist({
      ...draft,
      conflictingProcesses: draft.conflictingProcesses.filter((p) => p !== proc),
    });
  };

  const handleMergeDefaultConflicts = () => {
    const missing = DEFAULT_CONFLICTING_PROCESSES.filter(
      (item) => !draft.conflictingProcesses.some((p) => p.toLowerCase() === item.toLowerCase())
    );
    if (missing.length === 0) {
      onToast('已包含全部默认冲突提醒进程');
      return;
    }
    persist(
      { ...draft, conflictingProcesses: [...draft.conflictingProcesses, ...missing] },
      `已补充 ${missing.length} 个默认冲突提醒进程`
    );
  };

  const handleInstallService = async () => {
    setServiceBusy(true);
    try {
      const msg = await api.installWindowsService();
      onToast(msg);
      window.setTimeout(refreshServiceStatus, 1500);
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setServiceBusy(false);
    }
  };

  const handleUninstallService = async () => {
    setServiceBusy(true);
    try {
      const msg = await api.uninstallWindowsService();
      onToast(msg);
      window.setTimeout(refreshServiceStatus, 1500);
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setServiceBusy(false);
    }
  };

  const statusMeta = SERVICE_STATUS_LABEL[serviceStatus] ?? SERVICE_STATUS_LABEL.unknown;

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-slate-900">系统设置</h1>
        <p className="mt-1 text-xs text-slate-500">
          配置启动方式、Windows 服务、切换防抖、忽略进程、冲突进程列表与日志导出
        </p>
      </div>

      {/* Windows Service Registration */}
      <section className="space-y-3 rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <Server className="h-4 w-4 text-blue-600" />
            <h2 className="text-sm font-semibold text-slate-900">Windows 服务（高权限开机启动）</h2>
            <span
              className={`rounded-full px-2 py-0.5 text-[11px] font-medium ring-1 ${statusMeta.cls}`}
            >
              {statusMeta.text}
            </span>
          </div>
          <button
            onClick={refreshServiceStatus}
            className="flex items-center gap-1 rounded-lg bg-slate-100 px-2.5 py-1 text-xs text-slate-700 hover:bg-slate-200"
          >
            <RefreshCw className="h-3 w-3" />
            刷新状态
          </button>
        </div>

        <p className="text-xs text-slate-500">
          注册为系统服务（ProfilePulseService）后，开机自动启动并拉起托盘进程，可避免部分高权限全屏程序切档受限。注册或卸载时会弹出管理员权限确认（UAC），卸载或移动程序目录前请先停止并卸载服务。
        </p>

        <div className="flex flex-wrap items-center gap-2">
          <button
            onClick={handleInstallService}
            disabled={serviceBusy || serviceStatus === 'unsupported'}
            className="flex items-center gap-1.5 rounded-lg bg-blue-600 px-3.5 py-2 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-40"
          >
            <ShieldCheck className="h-3.5 w-3.5" />
            注册并启动服务
          </button>
          <button
            onClick={handleUninstallService}
            disabled={
              serviceBusy ||
              serviceStatus === 'notInstalled' ||
              serviceStatus === 'unsupported'
            }
            className="rounded-lg bg-white px-3.5 py-2 text-xs font-medium text-rose-700 ring-1 ring-rose-200 hover:bg-rose-50 disabled:opacity-40"
          >
            停止并卸载服务
          </button>
        </div>
      </section>

      {/* General & Debounce */}
      <section className="space-y-4 rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
        <div className="flex items-center justify-between">
          <div>
            <div className="text-sm font-medium text-slate-900">普通用户开机自启</div>
            <div className="text-xs text-slate-500">
              当前用户登录桌面后自动启动（如已注册 Windows 服务可关闭此项避免重复启动）
            </div>
          </div>
          <input
            type="checkbox"
            checked={draft.autostart}
            onChange={(e) => persist({ ...draft, autostart: e.target.checked })}
            className="h-4 w-4 accent-blue-600"
          />
        </div>

        <div className="flex items-center justify-between border-t border-slate-100 pt-4">
          <div>
            <div className="text-sm font-medium text-slate-900">启动时最小化到托盘</div>
            <div className="text-xs text-slate-500">自动启动后不弹出主设置窗口，仅驻留托盘</div>
          </div>
          <input
            type="checkbox"
            checked={draft.startMinimized}
            onChange={(e) => persist({ ...draft, startMinimized: e.target.checked })}
            className="h-4 w-4 accent-blue-600"
          />
        </div>

        <div className="flex items-center justify-between gap-4 border-t border-slate-100 pt-4">
          <div>
            <div className="text-sm font-medium text-slate-900">回退默认配置防抖（ms）</div>
            <div className="text-xs text-slate-500">
              切换到未命中规则的程序时延迟回退，避免弹窗或启动器一闪而过造成误切；Alt+Tab 切换界面和忽略列表中的进程不会触发回退。
            </div>
          </div>
          <div className="flex items-center gap-2">
            <input
              type="number"
              min={0}
              max={5000}
              step={20}
              value={draft.fallbackDebounceMs}
              onChange={(e) =>
                setDraft({
                  ...draft,
                  fallbackDebounceMs: Math.max(0, Number(e.target.value) || 0),
                })
              }
              onBlur={() => persist(draft)}
              className="w-24 rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 text-right font-mono text-xs text-slate-900 outline-none focus:border-blue-500"
            />
            <span className="text-xs text-slate-500">ms</span>
          </div>
        </div>
      </section>

      {/* Ignored Processes */}
      <section className="space-y-3 rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <div className="text-sm font-medium text-slate-900">忽略进程列表</div>
            <div className="text-xs text-slate-500">
              切换到这些系统组件或游戏覆盖层进程时保持当前外设配置不变，不触发回退。
            </div>
          </div>
          <button
            onClick={handleMergeDefaultIgnored}
            className="flex items-center gap-1 rounded-lg bg-slate-100 px-2.5 py-1 text-xs text-slate-700 hover:bg-slate-200"
            title="补齐缺失的内置默认忽略进程，不会删除你的自定义项"
          >
            <RotateCcw className="h-3 w-3" />
            补充默认项
          </button>
        </div>

        <div className="flex flex-wrap gap-1.5">
          {draft.ignoredProcesses.map((proc) => (
            <span
              key={proc}
              className="inline-flex items-center gap-1.5 rounded-lg bg-slate-100 px-2.5 py-1 font-mono text-xs text-slate-700 ring-1 ring-slate-200"
            >
              {proc}
              <button
                onClick={() => handleRemoveIgnore(proc)}
                className="text-slate-400 hover:text-rose-600"
              >
                <X className="h-3 w-3" />
              </button>
            </span>
          ))}
        </div>

        <div className="flex gap-2">
          <input
            value={newIgnore}
            onChange={(e) => setNewIgnore(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && handleAddIgnore()}
            placeholder="添加忽略进程名，例如 helper.exe"
            className="flex-1 rounded-lg border border-slate-300 bg-white px-3 py-2 font-mono text-xs text-slate-900 outline-none focus:border-blue-500"
          />
          <button
            onClick={handleAddIgnore}
            className="flex items-center gap-1 rounded-lg bg-slate-100 px-3 py-2 text-xs font-medium text-slate-700 ring-1 ring-slate-300 hover:bg-slate-200"
          >
            <Plus className="h-3.5 w-3.5" />
            添加
          </button>
        </div>
      </section>

      {/* Conflicting Driver Process List */}
      <section className="space-y-3 rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <div className="text-sm font-medium text-slate-900">冲突外设驱动提醒列表</div>
            <div className="text-xs text-slate-500">
              检测以下进程是否在后台运行并在状态总览中提醒，可自由增删其他外设驱动进程名。
            </div>
          </div>
          <div className="flex items-center gap-2.5">
            <button
              onClick={handleMergeDefaultConflicts}
              className="flex items-center gap-1 rounded-lg bg-slate-100 px-2.5 py-1 text-xs text-slate-700 hover:bg-slate-200"
              title="补齐缺失的内置默认冲突进程，不会删除你的自定义项"
            >
              <RotateCcw className="h-3 w-3" />
              补充默认项
            </button>
            <input
              type="checkbox"
              checked={draft.conflictWarningEnabled}
              onChange={(e) => persist({ ...draft, conflictWarningEnabled: e.target.checked })}
              className="h-4 w-4 accent-blue-600"
            />
          </div>
        </div>

        <div className="flex flex-wrap gap-1.5">
          {draft.conflictingProcesses.map((proc) => (
            <span
              key={proc}
              className="inline-flex items-center gap-1.5 rounded-lg bg-amber-50 px-2.5 py-1 font-mono text-xs text-amber-800 ring-1 ring-amber-200"
            >
              {proc}
              <button
                onClick={() => handleRemoveConflict(proc)}
                className="text-amber-500 hover:text-rose-600"
              >
                <X className="h-3 w-3" />
              </button>
            </span>
          ))}
        </div>

        <div className="flex gap-2">
          <input
            value={newConflict}
            onChange={(e) => setNewConflict(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && handleAddConflict()}
            placeholder="添加需检测的驱动进程名，例如 driver_agent.exe"
            className="flex-1 rounded-lg border border-slate-300 bg-white px-3 py-2 font-mono text-xs text-slate-900 outline-none focus:border-blue-500"
          />
          <button
            onClick={handleAddConflict}
            className="flex items-center gap-1 rounded-lg bg-slate-100 px-3 py-2 text-xs font-medium text-slate-700 ring-1 ring-slate-300 hover:bg-slate-200"
          >
            <Plus className="h-3.5 w-3.5" />
            添加
          </button>
        </div>

        {draft.conflictWarningEnabled && conflicts.length > 0 && (
          <div className="space-y-1.5 rounded-lg border border-amber-200 bg-amber-50 p-3 text-xs text-amber-800">
            <div className="flex items-center gap-1.5 font-medium">
              <AlertTriangle className="h-3.5 w-3.5" />
              当前检测到以下冲突进程正在运行：
            </div>
            {conflicts.map((c) => (
              <div key={c.processName} className="select-text font-mono text-[11px] text-amber-700">
                • {c.processName}
              </div>
            ))}
          </div>
        )}
      </section>

      {/* Merged Data & Log Directory */}
      <section className="space-y-3 rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="min-w-0 space-y-1">
            <div className="text-sm font-medium text-slate-900">数据与运行日志目录</div>
            <div className="select-text truncate font-mono text-[11px] text-slate-700">
              {configDir || '%APPDATA%\\ProfilePulse'}
            </div>
            <div className="text-[11px] text-slate-400">
              包含配置文件 config.json 与运行日志 logs\profilepulse.log（单文件上限 1 MB）
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <button
              onClick={onExportLogs}
              className="flex items-center gap-1.5 rounded-lg bg-blue-600 px-3 py-2 text-xs font-medium text-white hover:bg-blue-700"
            >
              <Download className="h-3.5 w-3.5" />
              导出运行日志
            </button>
            <button
              onClick={() => api.openConfigDirectory().catch((e) => onToast(String(e), true))}
              className="flex items-center gap-1.5 rounded-lg bg-white px-3 py-2 text-xs font-medium text-slate-700 ring-1 ring-slate-300 hover:bg-slate-50"
            >
              <FolderOpen className="h-3.5 w-3.5" />
              打开目录
            </button>
          </div>
        </div>
      </section>
    </div>
  );
};
