import React from 'react';
import {
  AlertTriangle,
  ArrowRight,
  CheckCircle2,
  Cpu,
  Layers,
  Lock,
  Monitor,
  ShieldAlert,
  Sparkles,
  Unlock,
} from 'lucide-react';
import type { AppConfig, NavTab, RuntimeSnapshot } from '../types';

interface DashboardViewProps {
  snapshot: RuntimeSnapshot;
  config: AppConfig;
  onRetryDeviceAction: (deviceId: string, actionId: string) => void;
  onSetLockedRule: (ruleId: string | null) => void;
  onNavigate: (tab: NavTab) => void;
}

export const DashboardView: React.FC<DashboardViewProps> = ({
  snapshot,
  config,
  onRetryDeviceAction,
  onSetLockedRule,
  onNavigate,
}) => {
  const hasDevices = config.devices.length > 0;
  const hasRules = config.rules.length > 0;
  const enabledRuleCount = config.rules.filter((r) => r.enabled).length;
  const showOnboarding = !hasDevices || !hasRules;

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-slate-900">状态总览</h1>
        <p className="mt-1 text-xs text-slate-500">
          查看当前前台窗口、命中规则与外设实时状态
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

      {showOnboarding && (
        <section className="space-y-3 rounded-xl border border-blue-200 bg-gradient-to-br from-blue-50/70 to-white p-5 shadow-sm">
          <div className="flex items-center gap-2">
            <Sparkles className="h-4 w-4 text-blue-600" />
            <h2 className="text-sm font-semibold text-slate-900">快速上手</h2>
            <span className="text-xs text-slate-500">按以下 3 步完成自动切档配置</span>
          </div>

          <div className="grid grid-cols-3 gap-3">
            <div
              className={`flex flex-col justify-between rounded-xl border p-3.5 ${
                hasDevices
                  ? 'border-emerald-200 bg-emerald-50/50'
                  : 'border-blue-200 bg-white shadow-sm'
              }`}
            >
              <div className="space-y-1.5">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-semibold text-slate-900">1. 添加外设与动作</span>
                  {hasDevices ? (
                    <span className="inline-flex items-center gap-1 rounded-full bg-emerald-100 px-2 py-0.5 text-[10px] font-medium text-emerald-700">
                      <CheckCircle2 className="h-3 w-3" />
                      已完成
                    </span>
                  ) : (
                    <span className="rounded-full bg-blue-100 px-2 py-0.5 text-[10px] font-medium text-blue-700">
                      当前步骤
                    </span>
                  )}
                </div>
                <p className="text-[11px] leading-relaxed text-slate-500">
                  通过网页驱动抓包录制切换指令，或导入已有配置，并可设置未命中规则时的默认挡位。
                </p>
              </div>
              <button
                onClick={() => onNavigate('devices')}
                className={`mt-3 inline-flex w-fit items-center gap-1 rounded-lg px-2.5 py-1.5 text-xs font-medium transition-colors ${
                  hasDevices
                    ? 'bg-white text-slate-700 ring-1 ring-slate-200 hover:bg-slate-50'
                    : 'bg-blue-600 text-white hover:bg-blue-700'
                }`}
              >
                {hasDevices ? '管理外设' : '前往添加外设'}
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            </div>

            <div
              className={`flex flex-col justify-between rounded-xl border p-3.5 ${
                hasRules
                  ? 'border-emerald-200 bg-emerald-50/50'
                  : hasDevices
                  ? 'border-blue-200 bg-white shadow-sm'
                  : 'border-slate-200 bg-slate-50/70'
              }`}
            >
              <div className="space-y-1.5">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-semibold text-slate-900">2. 绑定应用规则</span>
                  {hasRules ? (
                    <span className="inline-flex items-center gap-1 rounded-full bg-emerald-100 px-2 py-0.5 text-[10px] font-medium text-emerald-700">
                      <CheckCircle2 className="h-3 w-3" />
                      已完成
                    </span>
                  ) : hasDevices ? (
                    <span className="rounded-full bg-blue-100 px-2 py-0.5 text-[10px] font-medium text-blue-700">
                      下一步
                    </span>
                  ) : (
                    <span className="rounded-full bg-slate-200 px-2 py-0.5 text-[10px] font-medium text-slate-500">
                      待前置步骤
                    </span>
                  )}
                </div>
                <p className="text-[11px] leading-relaxed text-slate-500">
                  选择游戏或软件进程并绑定对应外设动作，支持多进程共用规则与窗口标题过滤。
                </p>
              </div>
              <button
                onClick={() => onNavigate('rules')}
                disabled={!hasDevices}
                className={`mt-3 inline-flex w-fit items-center gap-1 rounded-lg px-2.5 py-1.5 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-40 ${
                  hasDevices && !hasRules
                    ? 'bg-blue-600 text-white hover:bg-blue-700'
                    : 'bg-white text-slate-700 ring-1 ring-slate-200 hover:bg-slate-50'
                }`}
              >
                前往新建规则
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            </div>

            <div className="flex flex-col justify-between rounded-xl border border-slate-200 bg-slate-50/70 p-3.5">
              <div className="space-y-1.5">
                <div className="flex items-center justify-between">
                  <span className="text-xs font-semibold text-slate-900">3. 托盘常驻自动切换</span>
                  <span className="rounded-full bg-slate-200 px-2 py-0.5 text-[10px] font-medium text-slate-600">
                    自动运行
                  </span>
                </div>
                <p className="text-[11px] leading-relaxed text-slate-500">
                  关闭主窗口后自动驻留系统托盘，切换前台应用即刻下发挡位；详细切换记录可在「关于」页查看。
                </p>
              </div>
              <button
                onClick={() => onNavigate('settings')}
                className="mt-3 inline-flex w-fit items-center gap-1 rounded-lg bg-white px-2.5 py-1.5 text-xs font-medium text-slate-700 ring-1 ring-slate-200 hover:bg-slate-50"
              >
                查看系统设置
                <ArrowRight className="h-3.5 w-3.5" />
              </button>
            </div>
          </div>
        </section>
      )}

      <div className="grid grid-cols-3 gap-4">
        <div className="min-w-0 rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
          <div className="flex items-center justify-between text-xs text-slate-500">
            <span>当前前台进程</span>
            <Monitor className="h-4 w-4 text-slate-400" />
          </div>
          <div
            className="select-text mt-2 truncate text-base font-semibold text-slate-900"
            title={snapshot.currentApp?.processName ?? undefined}
          >
            {snapshot.currentApp ? (
              <span className="font-mono">{snapshot.currentApp.processName}</span>
            ) : (
              '等待窗口切换'
            )}
          </div>
          <div className="select-text mt-1 break-words text-[11px] leading-snug text-slate-500">
            {snapshot.currentApp?.windowTitle?.trim() ||
              (snapshot.currentApp ? '无窗口标题' : '监听中')}
          </div>
        </div>

        <div className="min-w-0 rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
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
          <div className="mt-1 flex items-center justify-between gap-2 text-[11px] text-slate-500">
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
                className="inline-flex shrink-0 items-center gap-1 rounded-lg bg-blue-600 px-2.5 py-1 text-[11px] font-medium text-white shadow-sm transition-colors hover:bg-blue-700"
              >
                <Lock className="h-3 w-3" />
                锁定当前
              </button>
            )}
          </div>
        </div>

        <div className="min-w-0 rounded-xl border border-slate-200 bg-white p-4 shadow-sm">
          <div className="flex items-center justify-between text-xs text-slate-500">
            <span>外设与规则</span>
            <Layers className="h-4 w-4 text-blue-600" />
          </div>
          <div className="mt-2 text-base font-semibold text-slate-900">
            {config.devices.length} 台外设 · {config.rules.length} 条规则
          </div>
          <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[11px] text-slate-500">
            <span>
              {!hasDevices
                ? '请先添加外设并录制动作'
                : !hasRules
                ? '已配置外设，待新建应用规则'
                : `已启用 ${enabledRuleCount} / ${config.rules.length} 条规则`}
            </span>
            {snapshot.wakeMonitorActive && (
              <span className="font-medium text-amber-600">· 等待设备唤醒补切</span>
            )}
          </div>
        </div>
      </div>

      {hasDevices && (
        <section className="space-y-3">
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold text-slate-800">外设状态</h2>
            <span className="text-xs text-slate-500">共 {config.devices.length} 台设备</span>
          </div>

          <div className="grid grid-cols-2 gap-3">
            {config.devices.map((dev) => {
              const st = snapshot.deviceStates.find((s) => s.deviceId === dev.deviceId);
              const isPending = Boolean(st?.pendingAction);
              const desiredAction = st?.desiredAction;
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
                    {desiredAction && (
                      <button
                        onClick={() => onRetryDeviceAction(dev.deviceId, desiredAction)}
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
        </section>
      )}
    </div>
  );
};
