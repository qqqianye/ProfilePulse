import React, { useEffect, useState } from 'react';
import { RefreshCw, Search, X } from 'lucide-react';
import { api } from '../lib/api';
import type { RunningAppInfo } from '../types';

interface ProcessPickerModalProps {
  onSelect: (app: RunningAppInfo) => void;
  onClose: () => void;
}

export const ProcessPickerModal: React.FC<ProcessPickerModalProps> = ({
  onSelect,
  onClose,
}) => {
  const [apps, setApps] = useState<RunningAppInfo[]>([]);
  const [query, setQuery] = useState('');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = async () => {
    setLoading(true);
    setError(null);
    try {
      const list = await api.listRunningApps();
      setApps(list);
    } catch (e) {
      setError(`无法获取窗口列表：${String(e)}`);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    load();
  }, []);

  const filtered = apps.filter((a) => {
    const q = query.trim().toLowerCase();
    if (!q) return true;
    return (
      a.processName.toLowerCase().includes(q) ||
      a.windowTitle.toLowerCase().includes(q) ||
      a.exePath.toLowerCase().includes(q)
    );
  });

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-sm">
      <div className="flex max-h-[80vh] w-full max-w-xl flex-col overflow-hidden rounded-2xl border border-slate-200 bg-white shadow-xl">
        <div className="flex items-center justify-between border-b border-slate-200 px-5 py-3.5">
          <div className="text-sm font-semibold text-slate-900">选择正在运行的程序</div>
          <div className="flex items-center gap-1.5">
            <button
              onClick={load}
              disabled={loading}
              className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-800"
              title="刷新列表"
            >
              <RefreshCw className={`h-4 w-4 ${loading ? 'animate-spin' : ''}`} />
            </button>
            <button
              onClick={onClose}
              className="rounded-lg p-1.5 text-slate-500 hover:bg-slate-100 hover:text-slate-800"
            >
              <X className="h-4 w-4" />
            </button>
          </div>
        </div>

        <div className="border-b border-slate-100 px-4 py-3">
          <div className="flex items-center gap-2 rounded-lg border border-slate-200 bg-slate-50 px-3 py-2">
            <Search className="h-3.5 w-3.5 text-slate-400" />
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="搜索进程名、窗口标题或路径..."
              className="flex-1 bg-transparent text-xs text-slate-900 outline-none"
            />
          </div>
        </div>

        <div className="flex-1 divide-y divide-slate-100 overflow-y-auto">
          {error ? (
            <div role="alert" className="p-8 text-center text-xs text-rose-700">
              {error}。请刷新重试。
            </div>
          ) : filtered.length === 0 ? (
            <div className="p-8 text-center text-xs text-slate-500">
              {loading ? '正在获取窗口列表…' : '未找到匹配的程序'}
            </div>
          ) : (
            filtered.map((app) => (
              <button
                key={JSON.stringify([app.exePath, app.windowTitle])}
                onClick={() => onSelect(app)}
                className="flex w-full items-center justify-between px-4 py-3 text-left hover:bg-slate-50"
              >
                <div className="min-w-0 pr-3">
                  <div className="flex items-center gap-2">
                    <span className="font-mono text-xs font-medium text-blue-700">
                      {app.processName}
                    </span>
                    <span className="truncate text-xs text-slate-700">{app.windowTitle}</span>
                  </div>
                  <div className="mt-0.5 truncate font-mono text-[11px] text-slate-400">
                    {app.exePath}
                  </div>
                </div>
                <span className="shrink-0 rounded bg-slate-100 px-2 py-0.5 font-mono text-[10px] text-slate-500">
                  PID {app.pid}
                </span>
              </button>
            ))
          )}
        </div>
      </div>
    </div>
  );
};
