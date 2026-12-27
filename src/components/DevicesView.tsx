import React, { useEffect, useRef, useState } from 'react';
import {
  ChevronDown,
  ChevronRight,
  Cpu,
  Download,
  Play,
  Plus,
  Radio,
  Shield,
  Trash2,
  Upload,
} from 'lucide-react';
import { api } from '../lib/api';
import type { AppConfig, DeviceConfig, HidMatcher, HidPacket } from '../types';
import { SnifferWizardModal } from './SnifferWizardModal';

interface DevicesViewProps {
  config: AppConfig;
  onConfigChange: (cfg: AppConfig) => void;
  onToast: (msg: string, isError?: boolean) => void;
}

export const DevicesView: React.FC<DevicesViewProps> = ({
  config,
  onConfigChange,
  onToast,
}) => {
  const [deviceDrafts, setDeviceDrafts] = useState(() => new Map<string, DeviceConfig>());
  const [changingDevices, setChangingDevices] = useState(() => new Set<string>());
  const [showSniffer, setShowSniffer] = useState(false);
  const [expandedAction, setExpandedAction] = useState<string | null>(null);
  const [jsonModal, setJsonModal] = useState<{ mode: 'import' | 'export'; text: string } | null>(
    null
  );
  const [importing, setImporting] = useState(false);
  const latestConfig = useRef(config);
  const pendingConfigWrite = useRef(Promise.resolve());
  const draftDevices = config.devices.map((dev) => deviceDrafts.get(dev.deviceId) ?? dev);

  useEffect(() => {
    latestConfig.current = config;
  }, [config]);

  const writeConfig = (write: (current: AppConfig) => Promise<AppConfig>) => {
    // 按提交顺序应用配置回包，避免较早的保存覆盖后续操作。
    const request = pendingConfigWrite.current.then(async () => {
      const cfg = await write(latestConfig.current);
      latestConfig.current = cfg;
      onConfigChange(cfg);
    });
    pendingConfigWrite.current = request.catch(() => {});
    return request;
  };

  const clearDeviceDraft = (deviceId: string, savedDraft?: DeviceConfig) => {
    setDeviceDrafts((current) => {
      // 保存期间仍可输入，只清掉本次提交的草稿。
      if (!current.has(deviceId) || (savedDraft && current.get(deviceId) !== savedDraft)) {
        return current;
      }
      const next = new Map(current);
      next.delete(deviceId);
      return next;
    });
  };

  const handleSaveDevice = async (device: DeviceConfig, draft = device) => {
    await writeConfig(() => api.upsertDevice(device));
    clearDeviceDraft(device.deviceId, draft);
  };

  const handleUpdateDefaultBinding = async (deviceId: string, actionId: string) => {
    try {
      await writeConfig((current) => {
        const others = current.defaultBindings.filter((b) => b.deviceId !== deviceId);
        return api.updateDefaultBindings(actionId ? [...others, { deviceId, actionId }] : others);
      });
      onToast('默认配置已更新');
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const updateLocalDevice = (device: DeviceConfig) => {
    setDeviceDrafts((current) => new Map(current).set(device.deviceId, device));
  };

  const commitDevice = (deviceId: string) => {
    const target = deviceDrafts.get(deviceId);
    if (target) {
      void handleSaveDevice(target).catch((e) => onToast(String(e), true));
    }
  };

  const changeDeviceStructure = async (deviceId: string, change: () => Promise<void>) => {
    setChangingDevices((current) => new Set(current).add(deviceId));
    try {
      await change();
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setChangingDevices((current) => {
        const next = new Set(current);
        next.delete(deviceId);
        return next;
      });
    }
  };

  const handleDeleteDevice = (dev: DeviceConfig) => {
    if (!window.confirm(`删除设备「${dev.name}」及其动作？相关绑定会一并移除，失去全部绑定的规则将停用。`)) {
      return;
    }
    return changeDeviceStructure(dev.deviceId, async () => {
      await writeConfig(() => api.deleteDevice(dev.deviceId));
      clearDeviceDraft(dev.deviceId);
      onToast(`已删除设备「${dev.name}」`);
    });
  };

  const handleAddMatcher = (dev: DeviceConfig) => {
    const next: DeviceConfig = {
      ...dev,
      matchers: [
        ...dev.matchers,
        {
          transport: 'usb',
          vid: dev.matchers[0]?.vid ?? '0x0000',
          pid: '0x0000',
          usagePage: dev.matchers[0]?.usagePage ?? '0xff00',
          usage: dev.matchers[0]?.usage ?? '0x0001',
        },
      ],
    };
    return changeDeviceStructure(dev.deviceId, () => handleSaveDevice(next, dev));
  };

  const handleDraftMatcherChange = (
    dev: DeviceConfig,
    idx: number,
    patch: Partial<HidMatcher>
  ) => {
    updateLocalDevice({
      ...dev,
      matchers: dev.matchers.map((m, i) => (i === idx ? { ...m, ...patch } : m)),
    });
  };

  const handleRemoveMatcher = (dev: DeviceConfig, idx: number) => {
    const matchers = dev.matchers.filter((_, i) => i !== idx);
    return changeDeviceStructure(dev.deviceId, () => handleSaveDevice({ ...dev, matchers }, dev));
  };

  const handleDraftPacketChange = (
    dev: DeviceConfig,
    actionId: string,
    pIdx: number,
    patch: Partial<HidPacket>,
    commitImmediately = false
  ) => {
    const packets = dev.actions[actionId].map((p, i) => (i === pIdx ? { ...p, ...patch } : p));
    const next = { ...dev, actions: { ...dev.actions, [actionId]: packets } };
    updateLocalDevice(next);
    if (commitImmediately) {
      void handleSaveDevice(next).catch((e) => onToast(String(e), true));
    }
  };

  const handleDeleteAction = (dev: DeviceConfig, actionId: string) => {
    if (!window.confirm(`删除动作「${actionId}」？相关绑定会一并移除，失去全部绑定的规则将停用。`)) {
      return;
    }
    const nextActions = { ...dev.actions };
    delete nextActions[actionId];
    return changeDeviceStructure(dev.deviceId, async () => {
      await handleSaveDevice({ ...dev, actions: nextActions }, dev);
      onToast(`已删除动作「${actionId}」`);
    });
  };

  const handleTestAction = async (deviceId: string, actionId: string) => {
    try {
      await pendingConfigWrite.current;
      const res = await api.testDeviceAction(deviceId, actionId);
      onToast(res);
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleExportJson = async () => {
    try {
      const text = await api.exportConfigJson();
      setJsonModal({ mode: 'export', text });
    } catch (e) {
      onToast(String(e), true);
    }
  };

  const handleConfirmImportJson = async () => {
    if (!jsonModal) return;
    setImporting(true);
    try {
      await writeConfig(() => api.importConfigJson(jsonModal.text));
      setDeviceDrafts(new Map());
      setJsonModal(null);
      onToast('配置 JSON 导入成功');
    } catch (e) {
      onToast(String(e), true);
    } finally {
      setImporting(false);
    }
  };

  const handleCopyExportJson = async () => {
    if (!jsonModal) return;
    try {
      if (!navigator.clipboard?.writeText) {
        throw new Error('当前环境不支持剪贴板 API');
      }
      await navigator.clipboard.writeText(jsonModal.text);
      onToast('已复制到剪贴板');
    } catch (e) {
      onToast(`复制失败：${String(e)}`, true);
    }
  };

  const handleInputKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'Enter' && !e.nativeEvent.isComposing) {
      e.currentTarget.blur();
    }
  };

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight text-slate-900">设备与动作</h1>
          <p className="mt-1 text-xs text-slate-500">
            通过网页驱动抓取外设切换指令、设置各设备默认回退配置，或导入已有 JSON 文件
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            onClick={() => setShowSniffer(true)}
            disabled={changingDevices.size > 0}
            className="flex items-center gap-1.5 rounded-lg bg-blue-600 px-3.5 py-2 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-40"
          >
            <Radio className="h-3.5 w-3.5" />
            抓包录制动作
          </button>
          <button
            onClick={handleExportJson}
            className="flex items-center gap-1 rounded-lg bg-white px-2.5 py-2 text-xs text-slate-700 ring-1 ring-slate-300 hover:bg-slate-50"
            title="导出配置"
          >
            <Download className="h-3.5 w-3.5" />
            导出
          </button>
          <button
            onClick={() => setJsonModal({ mode: 'import', text: '' })}
            className="flex items-center gap-1 rounded-lg bg-white px-2.5 py-2 text-xs text-slate-700 ring-1 ring-slate-300 hover:bg-slate-50"
            title="导入配置"
          >
            <Upload className="h-3.5 w-3.5" />
            导入
          </button>
        </div>
      </div>

      {draftDevices.length === 0 ? (
        <div className="rounded-2xl border border-dashed border-slate-300 bg-white p-10 text-center">
          <Cpu className="mx-auto h-8 w-8 text-slate-400" />
          <div className="mt-3 text-sm font-medium text-slate-700">尚未添加外设</div>
          <p className="mt-1 text-xs text-slate-500">
            点击上方「抓包录制动作」打开外设网页驱动并录制切换指令，或直接导入已有配置 JSON。
          </p>
        </div>
      ) : (
        <div className="space-y-4">
          {draftDevices.map((dev) => {
            const actionEntries = Object.entries(dev.actions);
            const actionIds = actionEntries.map(([id]) => id);
            const defaultAction =
              config.defaultBindings.find((b) => b.deviceId === dev.deviceId)?.actionId ?? '';

            return (
              <fieldset
                key={dev.deviceId}
                disabled={changingDevices.has(dev.deviceId)}
                className="min-w-0 space-y-4 rounded-xl border border-slate-200 bg-white p-4 shadow-sm disabled:opacity-60"
              >
                <div className="flex flex-wrap items-center justify-between gap-3 border-b border-slate-100 pb-3">
                  <div className="flex items-center gap-2.5">
                    <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-blue-50 ring-1 ring-blue-200">
                      <Cpu className="h-4 w-4 text-blue-600" />
                    </div>
                    <div>
                      <div className="text-sm font-semibold text-slate-900">{dev.name}</div>
                      <div className="select-text font-mono text-[11px] text-slate-400">
                        {dev.deviceId}
                      </div>
                    </div>
                  </div>

                  <button
                    onClick={() => handleDeleteDevice(dev)}
                    className="rounded-lg p-1.5 text-slate-400 hover:bg-rose-50 hover:text-rose-600"
                    title="删除设备"
                  >
                    <Trash2 className="h-4 w-4" />
                  </button>
                </div>

                {/* Default Fallback Profile with clear description */}
                <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-slate-200 bg-slate-50/80 px-3 py-2.5">
                  <div className="min-w-0 space-y-0.5">
                    <div className="flex items-center gap-1.5 text-xs font-medium text-slate-800">
                      <Shield className="h-3.5 w-3.5 text-blue-600" />
                      默认配置（未命中规则时回退）
                    </div>
                    <p className="text-[11px] text-slate-500">
                      前台窗口未命中任何应用规则时，经过回退防抖延迟后自动切换到该动作；选「不切换」则保持当前挡位不变。
                    </p>
                  </div>
                  <select
                    value={defaultAction}
                    onChange={(e) => handleUpdateDefaultBinding(dev.deviceId, e.target.value)}
                    className="shrink-0 rounded-lg border border-slate-300 bg-white px-2.5 py-1.5 font-mono text-xs text-slate-800 outline-none focus:border-blue-500"
                  >
                    <option value="">不切换</option>
                    {actionIds.map((act) => (
                      <option key={act} value={act}>
                        {act}
                      </option>
                    ))}
                  </select>
                </div>

                <div className="space-y-2">
                  <div className="flex items-center justify-between">
                    <span className="text-xs font-medium text-slate-600">
                      接收器名称（可配置无线接收器与有线连接共用动作，失焦或回车保存）
                    </span>
                    <button
                      onClick={() => handleAddMatcher(dev)}
                      className="flex items-center gap-1 text-[11px] text-blue-600 hover:text-blue-700"
                    >
                      <Plus className="h-3 w-3" />
                      添加接收器
                    </button>
                  </div>
                  <div className="space-y-1.5">
                    {dev.matchers.map((m, idx) => (
                      <div
                        key={idx}
                        className="grid grid-cols-12 items-center gap-2 rounded-lg bg-slate-50 px-2.5 py-2 font-mono text-[11px]"
                      >
                        <input
                          value={m.transport}
                          onChange={(e) =>
                            handleDraftMatcherChange(dev, idx, {
                              transport: e.target.value,
                            })
                          }
                          onBlur={() => commitDevice(dev.deviceId)}
                          onKeyDown={handleInputKeyDown}
                          placeholder="连接方式"
                          className="col-span-3 rounded border border-slate-200 bg-white px-2 py-1 text-slate-800 outline-none focus:border-blue-500"
                        />
                        <input
                          value={m.vid}
                          onChange={(e) =>
                            handleDraftMatcherChange(dev, idx, { vid: e.target.value })
                          }
                          onBlur={() => commitDevice(dev.deviceId)}
                          onKeyDown={handleInputKeyDown}
                          placeholder="VID"
                          className="col-span-2 rounded border border-slate-200 bg-white px-2 py-1 text-blue-700 outline-none focus:border-blue-500"
                        />
                        <input
                          value={m.pid}
                          onChange={(e) =>
                            handleDraftMatcherChange(dev, idx, { pid: e.target.value })
                          }
                          onBlur={() => commitDevice(dev.deviceId)}
                          onKeyDown={handleInputKeyDown}
                          placeholder="PID"
                          className="col-span-2 rounded border border-slate-200 bg-white px-2 py-1 text-blue-700 outline-none focus:border-blue-500"
                        />
                        <input
                          value={m.usagePage}
                          onChange={(e) =>
                            handleDraftMatcherChange(dev, idx, {
                              usagePage: e.target.value,
                            })
                          }
                          onBlur={() => commitDevice(dev.deviceId)}
                          onKeyDown={handleInputKeyDown}
                          placeholder="UsagePage"
                          className="col-span-2 rounded border border-slate-200 bg-white px-2 py-1 text-slate-700 outline-none focus:border-blue-500"
                        />
                        <input
                          value={m.usage}
                          onChange={(e) =>
                            handleDraftMatcherChange(dev, idx, { usage: e.target.value })
                          }
                          onBlur={() => commitDevice(dev.deviceId)}
                          onKeyDown={handleInputKeyDown}
                          placeholder="Usage"
                          className="col-span-2 rounded border border-slate-200 bg-white px-2 py-1 text-slate-700 outline-none focus:border-blue-500"
                        />
                        <button
                          onClick={() => handleRemoveMatcher(dev, idx)}
                          disabled={dev.matchers.length <= 1}
                          className="col-span-1 flex justify-end text-slate-400 hover:text-rose-600 disabled:opacity-30"
                        >
                          <Trash2 className="h-3.5 w-3.5" />
                        </button>
                      </div>
                    ))}
                  </div>
                </div>

                <div className="space-y-2">
                  <div className="text-xs font-medium text-slate-600">
                    已保存动作（{actionEntries.length}）
                  </div>
                  <div className="divide-y divide-slate-100 rounded-lg border border-slate-200 bg-slate-50/50">
                    {actionEntries.map(([actionId, packets]) => {
                      const key = `${dev.deviceId}:${actionId}`;
                      const isOpen = expandedAction === key;
                      return (
                        <div key={actionId} className="p-2.5">
                          <div className="flex items-center justify-between">
                            <button
                              onClick={() => setExpandedAction(isOpen ? null : key)}
                              className="flex items-center gap-2 text-left text-xs font-medium text-slate-800 hover:text-blue-700"
                            >
                              {isOpen ? (
                                <ChevronDown className="h-3.5 w-3.5 text-slate-400" />
                              ) : (
                                <ChevronRight className="h-3.5 w-3.5 text-slate-400" />
                              )}
                              <span className="font-mono text-blue-700">{actionId}</span>
                              <span className="rounded bg-slate-200/70 px-1.5 py-0.5 font-mono text-[10px] text-slate-600">
                                {packets.length} 包
                              </span>
                            </button>

                            <div className="flex items-center gap-2">
                              <button
                                onClick={() => handleTestAction(dev.deviceId, actionId)}
                                className="flex items-center gap-1 rounded-md bg-emerald-50 px-2.5 py-1 text-[11px] font-medium text-emerald-700 ring-1 ring-emerald-200 hover:bg-emerald-100"
                              >
                                <Play className="h-3 w-3" />
                                测试发送
                              </button>
                              <button
                                onClick={() => handleDeleteAction(dev, actionId)}
                                className="rounded p-1 text-slate-400 hover:text-rose-600"
                              >
                                <Trash2 className="h-3.5 w-3.5" />
                              </button>
                            </div>
                          </div>

                          {isOpen && (
                            <div className="mt-2.5 space-y-1.5 pl-5">
                              {packets.map((pkt, pIdx) => (
                                <div
                                  key={pIdx}
                                  className="grid grid-cols-12 items-center gap-2 font-mono text-[11px]"
                                >
                                  <select
                                    value={pkt.type}
                                    onChange={(e) =>
                                      handleDraftPacketChange(
                                        dev,
                                        actionId,
                                        pIdx,
                                        { type: e.target.value as 'output' | 'feature' },
                                        true
                                      )
                                    }
                                    className="col-span-2 rounded border border-slate-200 bg-white px-1.5 py-1 text-blue-700"
                                  >
                                    <option value="output">output</option>
                                    <option value="feature">feature</option>
                                  </select>
                                  <input
                                    value={pkt.reportId}
                                    onChange={(e) =>
                                      handleDraftPacketChange(dev, actionId, pIdx, {
                                        reportId: e.target.value,
                                      })
                                    }
                                    onBlur={() => commitDevice(dev.deviceId)}
                                    onKeyDown={handleInputKeyDown}
                                    className="col-span-2 rounded border border-slate-200 bg-white px-2 py-1 text-slate-800"
                                    placeholder="0x00"
                                  />
                                  <input
                                    value={pkt.hex}
                                    onChange={(e) =>
                                      handleDraftPacketChange(dev, actionId, pIdx, {
                                        hex: e.target.value,
                                      })
                                    }
                                    onBlur={() => commitDevice(dev.deviceId)}
                                    onKeyDown={handleInputKeyDown}
                                    className="col-span-6 rounded border border-slate-200 bg-white px-2 py-1 text-emerald-700"
                                  />
                                  <input
                                    type="number"
                                    min={0}
                                    max={5000}
                                    value={pkt.delayMs}
                                    onChange={(e) =>
                                      handleDraftPacketChange(dev, actionId, pIdx, {
                                        delayMs: Math.min(
                                          5000,
                                          Math.max(0, Math.trunc(Number(e.target.value) || 0))
                                        ),
                                      })
                                    }
                                    onBlur={() => commitDevice(dev.deviceId)}
                                    onKeyDown={handleInputKeyDown}
                                    className="col-span-2 rounded border border-slate-200 bg-white px-2 py-1 text-slate-600"
                                    title="delayMs"
                                  />
                                </div>
                              ))}
                            </div>
                          )}
                        </div>
                      );
                    })}
                  </div>
                </div>
              </fieldset>
            );
          })}
        </div>
      )}

      {showSniffer && (
        <SnifferWizardModal
          devices={draftDevices}
          onClose={() => setShowSniffer(false)}
          onSaveDevice={(device) => handleSaveDevice(device, deviceDrafts.get(device.deviceId))}
          onToast={onToast}
        />
      )}

      {jsonModal && (
        <div className="fixed inset-0 z-50 flex items-center justify-center bg-slate-900/40 p-4 backdrop-blur-sm">
          <div className="w-full max-w-xl space-y-4 rounded-2xl border border-slate-200 bg-white p-5 shadow-xl">
            <div className="text-sm font-semibold text-slate-900">
              {jsonModal.mode === 'export' ? '导出配置 JSON' : '导入配置 JSON'}
            </div>
            {jsonModal.mode === 'import' && (
              <p className="rounded-lg border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-800">
                导入将替换当前的设备、动作、规则与设置，并在替换前自动备份当前配置。
              </p>
            )}
            <textarea
              rows={14}
              value={jsonModal.text}
              disabled={importing}
              readOnly={jsonModal.mode === 'export'}
              onChange={(e) => setJsonModal({ ...jsonModal, text: e.target.value })}
              placeholder="在此粘贴配置 JSON 内容..."
              className="w-full rounded-xl border border-slate-200 bg-slate-50 p-3 font-mono text-xs text-slate-800 outline-none focus:border-blue-500"
            />
            <div className="flex justify-end gap-2">
              <button
                onClick={() => setJsonModal(null)}
                disabled={importing}
                className="rounded-lg px-3.5 py-2 text-xs text-slate-600 hover:bg-slate-100 disabled:opacity-40"
              >
                关闭
              </button>
              {jsonModal.mode === 'export' ? (
                <button
                  onClick={handleCopyExportJson}
                  className="rounded-lg bg-blue-600 px-4 py-2 text-xs font-medium text-white hover:bg-blue-700"
                >
                  复制到剪贴板
                </button>
              ) : (
                <button
                  onClick={handleConfirmImportJson}
                  disabled={importing}
                  className="rounded-lg bg-blue-600 px-4 py-2 text-xs font-medium text-white hover:bg-blue-700 disabled:opacity-40"
                >
                  {importing ? '正在导入…' : '确认备份并替换配置'}
                </button>
              )}
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
