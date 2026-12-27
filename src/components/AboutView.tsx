import React, { useEffect, useState } from 'react';
import { FolderOpen, Info, ShieldCheck, Zap } from 'lucide-react';
import { api } from '../lib/api';

interface AboutViewProps {
  onToast: (msg: string, isError?: boolean) => void;
}

export const AboutView: React.FC<AboutViewProps> = ({ onToast }) => {
  const [configDir, setConfigDir] = useState('');
  const [logPath, setLogPath] = useState('');

  useEffect(() => {
    api.getConfigDirPath().then(setConfigDir).catch(() => {});
    api.getLogFilePath().then(setLogPath).catch(() => {});
  }, []);

  return (
    <div className="space-y-6">
      <div>
        <h1 className="text-xl font-semibold tracking-tight text-slate-900">关于</h1>
        <p className="mt-1 text-xs text-slate-500">软件版本与基本信息</p>
      </div>

      <section className="rounded-xl border border-slate-200 bg-white p-5 shadow-sm">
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
      </section>

      <section className="space-y-3 rounded-xl border border-slate-200 bg-white p-5 shadow-sm">
        <div className="flex items-center gap-2 text-sm font-semibold text-slate-900">
          <Info className="h-4 w-4 text-blue-600" />
          技术与运行信息
        </div>

        <dl className="divide-y divide-slate-100 text-xs">
          <div className="flex items-center justify-between py-2.5">
            <dt className="text-slate-500">应用框架</dt>
            <dd className="font-mono text-slate-800">Tauri v2 · Rust · React · WebView2</dd>
          </div>
          <div className="flex items-center justify-between py-2.5">
            <dt className="text-slate-500">设备通信</dt>
            <dd className="font-mono text-slate-800">hidapi（原生 USB HID）</dd>
          </div>
          <div className="flex items-center justify-between py-2.5">
            <dt className="text-slate-500">运行形态</dt>
            <dd className="text-slate-800">绿色便携版 · 系统托盘常驻 · 支持 Windows 服务</dd>
          </div>
          <div className="flex items-center justify-between gap-4 py-2.5">
            <dt className="shrink-0 text-slate-500">配置目录</dt>
            <dd className="select-text truncate font-mono text-slate-700">
              {configDir || '%APPDATA%\\ProfilePulse'}
            </dd>
          </div>
          <div className="flex items-center justify-between gap-4 py-2.5">
            <dt className="shrink-0 text-slate-500">日志文件</dt>
            <dd className="select-text truncate font-mono text-slate-700">
              {logPath || '%APPDATA%\\ProfilePulse\\logs\\profilepulse.log'}
            </dd>
          </div>
          <div className="flex items-center justify-between py-2.5">
            <dt className="text-slate-500">开源协议</dt>
            <dd className="font-mono text-slate-800">MIT License</dd>
          </div>
        </dl>

        <div className="flex items-center justify-between border-t border-slate-100 pt-3">
          <span className="flex items-center gap-1.5 text-[11px] text-slate-500">
            <ShieldCheck className="h-3.5 w-3.5 text-emerald-600" />
            仅在本地读取前台窗口与发送已保存的外设指令，不上传任何个人数据。
          </span>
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
