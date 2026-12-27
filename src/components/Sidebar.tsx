import React from 'react';
import {
  Activity,
  Cpu,
  GitBranch,
  Info,
  Pause,
  Play,
  Power,
  Settings as SettingsIcon,
  Zap,
} from 'lucide-react';
import type { NavTab } from '../types';

interface SidebarProps {
  activeTab: NavTab;
  onSelectTab: (tab: NavTab) => void;
  paused: boolean;
  onTogglePause: () => void;
  onQuitApp: () => void;
  deviceCount: number;
  ruleCount: number;
}

const NAV_ITEMS: { id: NavTab; label: string; icon: React.ComponentType<{ className?: string }> }[] =
  [
    { id: 'dashboard', label: '状态总览', icon: Activity },
    { id: 'devices', label: '设备与动作', icon: Cpu },
    { id: 'rules', label: '应用规则', icon: GitBranch },
    { id: 'settings', label: '系统设置', icon: SettingsIcon },
    { id: 'about', label: '关于', icon: Info },
  ];

export const Sidebar: React.FC<SidebarProps> = ({
  activeTab,
  onSelectTab,
  paused,
  onTogglePause,
  onQuitApp,
  deviceCount,
  ruleCount,
}) => {
  return (
    <aside className="flex h-full w-56 shrink-0 flex-col border-r border-slate-200 bg-white px-3 py-5">
      <div className="mb-7 flex items-center gap-2.5 px-2.5">
        <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-blue-50 ring-1 ring-blue-200">
          <Zap className="h-4 w-4 text-blue-600" />
        </div>
        <div>
          <div className="text-sm font-semibold tracking-tight text-slate-900">ProfilePulse</div>
          <div className="text-[11px] text-slate-500">外设配置自动切换</div>
        </div>
      </div>

      <nav className="flex-1 space-y-1">
        {NAV_ITEMS.map((item) => {
          const Icon = item.icon;
          const active = activeTab === item.id;
          const badge =
            item.id === 'devices'
              ? deviceCount
              : item.id === 'rules'
                ? ruleCount
                : null;
          return (
            <button
              key={item.id}
              onClick={() => onSelectTab(item.id)}
              className={`flex w-full items-center justify-between rounded-lg px-3 py-2 text-sm font-medium transition-colors ${
                active
                  ? 'bg-blue-50 text-blue-700 ring-1 ring-blue-200'
                  : 'text-slate-600 hover:bg-slate-100 hover:text-slate-900'
              }`}
            >
              <span className="flex items-center gap-2.5">
                <Icon className="h-4 w-4" />
                {item.label}
              </span>
              {badge !== null && badge > 0 && (
                <span className="rounded-full bg-slate-100 px-1.5 py-0.5 font-mono text-[10px] text-slate-600">
                  {badge}
                </span>
              )}
            </button>
          );
        })}
      </nav>

      <div className="space-y-2.5 border-t border-slate-200 pt-4">
        <button
          onClick={onTogglePause}
          className={`flex w-full items-center justify-center gap-2 rounded-lg px-3 py-2 text-xs font-medium transition-colors ${
            paused
              ? 'bg-amber-50 text-amber-700 ring-1 ring-amber-200 hover:bg-amber-100'
              : 'bg-emerald-50 text-emerald-700 ring-1 ring-emerald-200 hover:bg-emerald-100'
          }`}
        >
          {paused ? (
            <>
              <Play className="h-3.5 w-3.5" />
              已暂停 · 点击恢复
            </>
          ) : (
            <>
              <Pause className="h-3.5 w-3.5" />
              运行中 · 点击暂停
            </>
          )}
        </button>

        <button
          onClick={onQuitApp}
          className="flex w-full items-center justify-center gap-2 rounded-lg bg-white px-3 py-2 text-xs font-medium text-rose-600 ring-1 ring-rose-200 transition-colors hover:bg-rose-50 hover:text-rose-700"
          title="彻底退出程序与后台托盘进程"
        >
          <Power className="h-3.5 w-3.5" />
          完全退出
        </button>

        <div className="rounded-lg bg-slate-50 px-2.5 py-2 text-[11px] leading-relaxed text-slate-500">
          关闭窗口后会在系统托盘继续运行；如需彻底结束进程，请点击上方「完全退出」。
        </div>
      </div>
    </aside>
  );
};
