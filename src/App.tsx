import React, { useCallback, useEffect, useRef, useState } from 'react';
import { save } from '@tauri-apps/plugin-dialog';
import { AboutView } from './components/AboutView';
import { DashboardView } from './components/DashboardView';
import { DevicesView } from './components/DevicesView';
import { RulesView } from './components/RulesView';
import { SettingsView } from './components/SettingsView';
import { Sidebar } from './components/Sidebar';
import { api } from './lib/api';
import type { AppConfig, NavTab, RuntimeSnapshot } from './types';

const EMPTY_CONFIG: AppConfig = {
  schemaVersion: 2,
  settings: {
    fallbackDebounceMs: 120,
    ignoredProcesses: [],
    conflictingProcesses: [],
    autostart: false,
    startMinimized: true,
  },
  devices: [],
  rules: [],
  defaultBindings: [],
};

const EMPTY_SNAPSHOT: RuntimeSnapshot = {
  paused: false,
  wakeMonitorActive: false,
  currentApp: null,
  activeRuleName: '等待窗口切换',
  activeRuleId: null,
  isDefaultProfile: true,
  lockedRuleId: null,
  lockedRuleName: null,
  deviceStates: [],
  logs: [],
  conflictingDrivers: [],
};

export const App: React.FC = () => {
  const [activeTab, setActiveTab] = useState<NavTab>('dashboard');
  const [config, setConfig] = useState<AppConfig>(EMPTY_CONFIG);
  const [snapshot, setSnapshot] = useState<RuntimeSnapshot>(EMPTY_SNAPSHOT);
  const [toast, setToast] = useState<{ msg: string; isError: boolean } | null>(null);
  const toastTimerRef = useRef<number | null>(null);

  const showToast = useCallback((msg: string, isError = false) => {
    if (toastTimerRef.current !== null) {
      window.clearTimeout(toastTimerRef.current);
    }
    setToast({ msg, isError });
    toastTimerRef.current = window.setTimeout(() => {
      toastTimerRef.current = null;
      setToast(null);
    }, 3500);
  }, []);

  useEffect(() => {
    return () => {
      if (toastTimerRef.current !== null) {
        window.clearTimeout(toastTimerRef.current);
      }
    };
  }, []);

  const refreshAll = useCallback(async () => {
    try {
      const [cfg, snap] = await Promise.all([
        api.getConfig(),
        api.getRuntimeSnapshot(),
      ]);
      setConfig(cfg);
      setSnapshot(snap);
    } catch {
      // Allow preview outside Tauri runtime
    }
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;

    refreshAll();
    api
      .onRuntimeUpdated(() => {
        if (disposed) return;
        api
          .getRuntimeSnapshot()
          .then((snap) => {
            if (!disposed) {
              setSnapshot(snap);
            }
          })
          .catch(() => {});
      })
      .then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch(() => {});

    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [refreshAll]);

  const handleTogglePause = async () => {
    try {
      const next = await api.setPaused(!snapshot.paused);
      setSnapshot(next);
      showToast(next.paused ? '已暂停自动切换' : '已恢复自动切换');
    } catch (e) {
      showToast(String(e), true);
    }
  };

  const handleQuitApp = async () => {
    try {
      await api.quitApp();
    } catch (e) {
      showToast(String(e), true);
    }
  };

  const handleSetLockedRule = async (ruleId: string | null) => {
    try {
      const next = await api.setLockedRule(ruleId);
      setSnapshot(next);
      if (next.lockedRuleName) {
        showToast(`已锁定配置：${next.lockedRuleName}`);
      } else {
        showToast('已解除配置锁定，恢复自动切换');
      }
    } catch (e) {
      showToast(String(e), true);
    }
  };

  const handleClearLogs = async () => {
    await api.clearLogs();
    const snap = await api.getRuntimeSnapshot();
    setSnapshot(snap);
  };

  const handleExportLogs = async () => {
    try {
      const dest = await save({
        title: '导出运行日志',
        defaultPath: 'profilepulse.log',
        filters: [
          { name: '日志文件', extensions: ['log', 'txt'] },
          { name: '所有文件', extensions: ['*'] },
        ],
      });
      if (!dest) return;
      const msg = await api.exportLogsToPath(dest);
      showToast(msg);
    } catch (e) {
      showToast(String(e), true);
    }
  };

  const handleRetryDeviceAction = async (deviceId: string, actionId: string) => {
    try {
      const msg = await api.retryDeviceAction(deviceId, actionId);
      showToast(msg);
    } catch (e) {
      showToast(String(e), true);
    }
  };

  return (
    <div className="flex h-screen w-screen overflow-hidden bg-slate-50 text-slate-900">
      <Sidebar
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        paused={snapshot.paused}
        onTogglePause={handleTogglePause}
        onQuitApp={handleQuitApp}
        deviceCount={config.devices.length}
        ruleCount={config.rules.length}
      />

      <main className="relative flex-1 overflow-y-auto px-7 py-6">
        {activeTab === 'dashboard' && (
          <DashboardView
            snapshot={snapshot}
            config={config}
            onRetryDeviceAction={handleRetryDeviceAction}
            onSetLockedRule={handleSetLockedRule}
            onNavigate={setActiveTab}
          />
        )}
        {activeTab === 'devices' && (
          <DevicesView
            config={config}
            onConfigChange={setConfig}
            onToast={showToast}
          />
        )}
        {activeTab === 'rules' && (
          <RulesView
            config={config}
            lockedRuleId={snapshot.lockedRuleId}
            onSetLockedRule={handleSetLockedRule}
            onConfigChange={setConfig}
            onToast={showToast}
          />
        )}
        {activeTab === 'settings' && (
          <SettingsView
            config={config}
            conflicts={snapshot.conflictingDrivers}
            onConfigChange={setConfig}
            onExportLogs={handleExportLogs}
            onToast={showToast}
          />
        )}
        {activeTab === 'about' && (
          <AboutView
            logs={snapshot.logs}
            devices={config.devices}
            onClearLogs={handleClearLogs}
          />
        )}

        {toast && (
          <div
            className={`fixed bottom-5 right-5 z-50 max-w-md rounded-xl border px-4 py-2.5 text-xs font-medium shadow-lg ${
              toast.isError
                ? 'border-rose-200 bg-rose-50 text-rose-700'
                : 'border-slate-200 bg-white text-slate-800'
            }`}
          >
            {toast.msg}
          </div>
        )}
      </main>
    </div>
  );
};

export default App;
