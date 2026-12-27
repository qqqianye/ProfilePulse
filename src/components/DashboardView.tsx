import React from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  Clock,
  Cpu,
  Download,
  Lock,
  Monitor,
  Radio,
  ShieldAlert,
  Trash2,
  Unlock,
} from 'lucide-react';
import type { AppConfig, RuntimeSnapshot, SwitchStatus } from '../types';

interface DashboardViewProps {
  snapshot: RuntimeSnapshot;
  config: AppConfig;
  onClearLogs: () => void;
  onExportLogs: () => void;
  onQuickTest: (deviceId: string, actionId: string) => void;
  onSetLockedRule: (ruleId: string | null) => void;
}

const STATUS_BADGE: Record<SwitchStatus, { label: string; cls: string }> = {
  applied: {
    label: '已切换',
    cls: 'bg-emerald-50 text-emerald-700 ring-1 ring-emerald-200',
  },
  skippedIdempotent: {
    label: '未变化',
    cls: 'bg-slate-100 text-slate-600 ring-1 ring-slate-200',
  },
  pendingSleep: {
    label: '等待唤醒',
    cls: 'bg-amber-50 text-amber-700 ring-1 ring-amber-200',
  },
  wakeRetried: {
    label: '唤醒补切',
    cls: 'bg-blue-50 text-blue-700 ring-1 ring-blue-200',
  },
  failed: {
    label: '失败',
    cls: 'bg-rose-50 text-rose-700 ring-1 ring-rose-200',
  },
};

export const DashboardView: React.FC<DashboardViewProps> = ({
  snapshot,
  config,
  onClearLogs,
  onExportLogs,
  onQuickTest,
  onSetLockedRule,
}) => {
  const deviceMap = new Map(config.devices.map((d) => [d.deviceId, d]));

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-slate-900">状态总览</h1>
        <p className="mt-1 text-xs text-slate-500">
          查看当前前台窗口、命中规则、设备状态与最近切换记录
        </p>
      </div>

      {snapshot.lockedRuleId && (
        <div className="flex items-center justify-between gap-3 rounded-xl border border-blue-200 bg-blue-50 p-3.5">
          <div className="flex items-center gap-2.5 text-xs text-blue-900">
            <Lock className="h-4 w-4 shrink-0 text-blue-600" />
            <div>
              <span className="font-medium">
                已锁定配置：{snapshot.lockedRuleName ?? snapshot.activeRuleName}
              </span>
              <span className="ml-2 text-blue-700">
                切换前台窗口时将保持此配置不变
              </span>
            </div>
          </div>
          <button
            onClick={() => onSetLockedRule(null)}
            className="flex shrink-0 items-center gap-1 rounded-lg bg-white px-2.5 py-1 text-xs font-medium text-blue-700 ring-1 ring-blue-300 hover:bg-blue-100"
          >
            <Unlock className="h-3.5 w-3.5" />
            解除锁定
          </button>
        </div>
      )}

      {snapshot.conflictingDrivers.length > 0 && (
        <div className="rounded-xl border border-amber-200 bg-amber-50 p-3.5">
          <div className="flex items-start gap-2.5">
            <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-amber-600" />
            <div className="space-y-1 text-xs">
              <div className="font-medium text-amber-900">
                检测到可能冲突的进程正在运行
              </div>
              <div className="space-y-0.5 text-amber-800">
                {snapshot.conflictingDrivers.map((d) => (
                  <div key={d.processName}>
                    <span className="select-text font-mono font-medium">{d.processName}</span> —{' '}
                    {d.hint}
                  </div>
                ))}
              </div>
            </div>
          </div>
        </div>
      )}

      <div className="grid grid-cols-3 gap-4">
        <div className="rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
          <div className="flex items-center justify-between text-xs text-slate-500">
            <span>当前前台进程</span>
            <Monitor className="h-4 w-4 text-slate-400" />
          </div>
          <div className="select-text mt-2 truncate font-mono text-base font-semibold text-slate-900">
            {snapshot.currentApp?.processName ?? '等待窗口切换'}
          </div>
          <div className="select-text mt-1 truncate text-[11px] text-slate-500">
            {snapshot.currentApp?.windowTitle || snapshot.currentApp?.exePath || '监听中'}
          </div>
        </div>

        <div className="rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
          <div className="flex items-center justify-between text-xs text-slate-500">
            <span>当前规则</span>
            {snapshot.lockedRuleId ? (
              <Lock className="h-4 w-4 text-blue-600" />
            ) : (
              <CheckCircle2
                className={`h-4 w-4 ${snapshot.isDefaultProfile ? 'text-slate-400' : 'text-blue-600'}`}
              />
            )}
          </div>
          <div className="mt-2 truncate text-base font-semibold text-slate-900">
            {snapshot.activeRuleName}
          </div>
          <div className="mt-1 flex items-center justify-between text-[11px] text-slate-500">
            <span>
              {snapshot.lockedRuleId
                ? '已手动锁定'
                : snapshot.isDefaultProfile
                ? `回退延迟 ${config.settings.fallbackDebounceMs} ms`
                : '已命中应用规则'}
            </span>
            {!snapshot.lockedRuleId && (
              <button
                onClick={() =>
                  onSetLockedRule(snapshot.activeRuleId ?? '__default__')
                }
                className="text-blue-600 hover:text-blue-700"
              >
                锁定当前
              </button>
            )}
          </div>
        </div>

        <div className="rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
          <div className="flex items-center justify-between text-xs text-slate-500">
            <span>休眠唤醒补切</span>
            <Radio
              className={`h-4 w-4 ${
                snapshot.wakeMonitorActive ? 'animate-pulse text-amber-600' : 'text-emerald-600'
              }`}
            />
          </div>
          <div className="mt-2 text-base font-semibold text-slate-900">
            {snapshot.wakeMonitorActive ? '等待设备唤醒' : '空闲'}
          </div>
          <div className="mt-1 text-[11px] text-slate-500">
            {snapshot.wakeMonitorActive
              ? '检测到设备未就绪，将在唤醒或重连后自动重试'
              : '所有设备状态已同步'}
          </div>
        </div>
      </div>

      <section className="space-y-3">
        <div className="flex items-center justify-between">
          <h2 className="text-sm font-semibold text-slate-800">外设状态</h2>
          <span className="text-xs text-slate-500">共 {config.devices.length} 台设备</span>
        </div>

        {config.devices.length === 0 ? (
          <div className="rounded-xl border border-dashed border-slate-300 bg-white p-6 text-center text-xs text-slate-500">
            尚未配置外设，请前往「设备与动作」通过网页驱动抓包添加设备。
          </div>
        ) : (
          <div className="grid grid-cols-2 gap-3">
            {config.devices.map((dev) => {
              const st = snapshot.deviceStates.find((s) => s.deviceId === dev.deviceId);
              const isPending = Boolean(st?.pendingAction);
              return (
                <div
                  key={dev.deviceId}
                  className="rounded-xl border border-slate-200 bg-white p-4 shadow-sm"
                >
                  <div className="flex items-center justify-between">
                    <div className="flex items-center gap-2">
                      <Cpu className="h-4 w-4 text-blue-600" />
                      <span className="text-sm font-medium text-slate-900">{dev.name}</span>
                      <span className="select-text font-mono text-[11px] text-slate-400">
                        {dev.deviceId}
                      </span>
                    </div>
                    {isPending ? (
                      <span className="inline-flex items-center gap-1 rounded-full bg-amber-50 px-2 py-0.5 text-[11px] font-medium text-amber-700 ring-1 ring-amber-200">
                        <AlertTriangle className="h-3 w-3" />
                        待补切: {st?.pendingAction}
                      </span>
                    ) : (
                      <span className="rounded-full bg-emerald-50 px-2 py-0.5 text-[11px] text-emerald-700 ring-1 ring-emerald-200">
                        {st?.actualAction ?? '未触发'}
                      </span>
                    )}
                  </div>

                  <div className="mt-3 flex items-center justify-between text-[11px] text-slate-500">
                    <span>
                      目标动作：
                      <span className="select-text font-mono text-slate-700">
                        {st?.desiredAction ?? '—'}
                      </span>
                      {st?.lastTransport && (
                        <span className="ml-2 text-slate-400">({st.lastTransport})</span>
                      )}
                    </span>
                    {st?.desiredAction && (
                      <button
                        onClick={() => onQuickTest(dev.deviceId, st.desiredAction!)}
                        className="text-blue-600 hover:text-blue-700"
                      >
                        重试
                      </button>
                    )}
                  </div>

                  {st?.lastError && (
                    <div className="select-text mt-2 truncate rounded bg-rose-50 px-2 py-1 text-[11px] text-rose-700">
                      {st.lastError}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </section>

      <section className="space-y-3">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Clock className="h-4 w-4 text-slate-500" />
            <h2 className="text-sm font-semibold text-slate-800">切换记录</h2>
          </div>
          <div className="flex items-center gap-3">
            <button
              onClick={onExportLogs}
              className="flex items-center gap-1 text-xs text-blue-600 hover:text-blue-700"
            >
              <Download className="h-3.5 w-3.5" />
              导出运行日志
            </button>
            {snapshot.logs.length > 0 && (
              <button
                onClick={onClearLogs}
                className="flex items-center gap-1 text-xs text-slate-500 hover:text-slate-800"
              >
                <Trash2 className="h-3.5 w-3.5" />
                清空列表
              </button>
            )}
          </div>
        </div>

        <div className="overflow-hidden rounded-xl border border-slate-200 bg-white shadow-sm">
          <div className="max-h-72 overflow-y-auto">
            <table className="w-full text-left text-xs">
              <thead className="sticky top-0 border-b border-slate-200 bg-slate-50 text-[11px] text-slate-500">
                <tr>
                  <th className="px-3.5 py-2.5">时间</th>
                  <th className="px-3.5 py-2.5">进程</th>
                  <th className="px-3.5 py-2.5">规则</th>
                  <th className="px-3.5 py-2.5">设备与动作</th>
                  <th className="px-3.5 py-2.5">状态</th>
                  <th className="px-3.5 py-2.5 text-right">耗时</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-slate-100">
                {snapshot.logs.length === 0 ? (
                  <tr>
                    <td colSpan={6} className="px-4 py-8 text-center text-slate-400">
                      暂无切换记录
                    </td>
                  </tr>
                ) : (
                  snapshot.logs.map((entry) => {
                    const badge = STATUS_BADGE[entry.status];
                    const devName = deviceMap.get(entry.deviceId)?.name ?? entry.deviceId;
                    return (
                      <tr key={entry.id} className="hover:bg-slate-50">
                        <td className="select-text whitespace-nowrap px-3.5 py-2 font-mono text-[11px] text-slate-500">
                          {entry.timestamp}
                        </td>
                        <td className="select-text max-w-[160px] truncate px-3.5 py-2 font-mono text-slate-800">
                          {entry.processName}
                        </td>
                        <td className="px-3.5 py-2 text-slate-700">{entry.ruleName}</td>
                        <td className="px-3.5 py-2">
                          <span className="text-slate-700">{devName}</span>
                          <span className="mx-1 text-slate-400">→</span>
                          <span className="select-text font-mono text-blue-700">
                            {entry.actionId}
                          </span>
                        </td>
                        <td className="px-3.5 py-2">
                          <span
                            className={`inline-block rounded-full px-2 py-0.5 text-[10px] font-medium ${badge.cls}`}
                            title={entry.detail ?? undefined}
                          >
                            {badge.label}
                          </span>
                        </td>
                        <td className="whitespace-nowrap px-3.5 py-2 text-right font-mono text-emerald-700">
                          {entry.latencyMs.toFixed(2)} ms
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
        </div>
      </section>
    </div>
  );
};
