import React from 'react';
import { FolderOpen, Zap } from 'lucide-react';
import { api } from '../lib/api';

interface AboutViewProps {
  onToast: (msg: string, isError?: boolean) => void;
}

export const AboutView: React.FC<AboutViewProps> = ({ onToast }) => {
  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-slate-900">关于</h1>
        <p className="mt-1 text-xs text-slate-500">软件版本与基本信息</p>
      </div>

      <section className="space-y-4 rounded-xl border border-slate-200 bg-white p-5 shadow-sm">
        <div className="flex items-center gap-3.5">
          <div className="flex h-12 w-12 items-center justify-center rounded-xl bg-blue-50 ring-1 ring-blue-200">
            <Zap className="h-6 w-6 text-blue-600" />
          </div>
          <div>
            <div className="flex items-center gap-2">
              <span className="text-base font-semibold text-slate-900">ProfilePulse</span>
              <span className="rounded-full bg-slate-100 px-2 py-0.5 font-mono text-[11px] text-slate-600 ring-1 ring-slate-200">
                v0.1.0
              </span>
            </div>
            <p className="mt-1 text-xs text-slate-500">
              面向 Windows 的通用外设自动切换配置工具，支持通过外设网页驱动抓取指令并在后台按前台程序自动切换。
            </p>
          </div>
        </div>

        <div className="flex flex-wrap items-center justify-between gap-3 border-t border-slate-100 pt-4 text-xs">
          <div className="flex items-center gap-2">
            <span className="text-slate-500">开源协议</span>
            <span className="font-mono text-slate-800">MIT License</span>
          </div>
          <button
            onClick={() => api.openConfigDirectory().catch((e) => onToast(String(e), true))}
            className="flex shrink-0 items-center gap-1.5 rounded-lg bg-white px-3 py-1.5 text-xs font-medium text-slate-700 ring-1 ring-slate-300 hover:bg-slate-50"
          >
            <FolderOpen className="h-3.5 w-3.5" />
            打开配置目录
          </button>
        </div>
      </section>
    </div>
  );
};
