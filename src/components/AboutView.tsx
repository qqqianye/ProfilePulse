import React from 'react';
import { Clock, Trash2, Zap } from 'lucide-react';
import { version } from '../../package.json';
import type { DeviceConfig, SwitchLogEntry, SwitchStatus } from '../types';

interface AboutViewProps {
  logs: SwitchLogEntry[];
  devices: DeviceConfig[];
  onClearLogs: () => void;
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

export const AboutView: React.FC<AboutViewProps> = ({ logs, devices, onClearLogs }) => {
  const deviceMap = new Map(devices.map((d) => [d.deviceId, d]));

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-slate-900">关于</h1>
        <p className="mt-1 text-xs text-slate-500">软件版本、基本信息与最近切换记录</p>
      </div>

      <section className="rounded-xl border border-slate-200 bg-white p-5 shadow-sm">
        <div className="flex items-start justify-between gap-4">
          <div className="flex items-center gap-3.5">
            <div className="flex h-12 w-12 shrink-0 items-center justify-center rounded-xl bg-blue-50 ring-1 ring-blue-200">
              <Zap className="h-6 w-6 text-blue-600" />
            </div>
            <div>
              <div className="flex items-center gap-2">
                <span className="text-base font-semibold text-slate-900">ProfilePulse</span>
                <span className="rounded-full bg-slate-100 px-2 py-0.5 font-mono text-[11px] text-slate-600 ring-1 ring-slate-200">
                  v{version}
                </span>
              </div>
              <p className="mt-1 text-xs text-slate-500">
                面向 Windows 的通用外设自动切换配置工具，支持通过外设网页驱动抓取指令并在后台按前台程序自动切换。
              </p>
            </div>
          </div>

          <div className="shrink-0 text-xs text-slate-500">
            开源协议：<span className="font-mono text-slate-800">MIT License</span>
          </div>
        </div>
      </section>

      <section className="space-y-3">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-2">
            <Clock className="h-4 w-4 text-slate-500" />
            <h2 className="text-sm font-semibold text-slate-800">切换记录</h2>
          </div>
          {logs.length > 0 && (
            <button
              onClick={onClearLogs}
              className="flex items-center gap-1 text-xs text-slate-500 hover:text-slate-800"
            >
              <Trash2 className="h-3.5 w-3.5" />
              清空列表
            </button>
          )}
        </div>

        <div className="overflow-hidden rounded-xl border border-slate-200 bg-white shadow-sm">
          <div className="max-h-96 overflow-y-auto">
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
                {logs.length === 0 ? (
                  <tr>
                    <td colSpan={6} className="px-4 py-8 text-center text-slate-400">
                      暂无切换记录
                    </td>
                  </tr>
                ) : (
                  logs.map((entry) => {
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
