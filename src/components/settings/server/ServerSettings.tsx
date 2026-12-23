import React, { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { commands, type NewServerApiKey, type ServerStatus } from "@/bindings";
import { useSettings } from "../../../hooks/useSettings";
import { SettingsGroup } from "../../ui/SettingsGroup";
import { SettingContainer } from "../../ui/SettingContainer";
import { Switch } from "../../ui/Switch";
import { Input } from "../../ui/Input";
import { Button } from "../../ui/Button";

const formatTime = (unixSeconds: number) =>
  new Date(unixSeconds * 1000).toLocaleString();

/** Numbered instructions at the top of a group. */
const Steps: React.FC<{ steps: string[] }> = ({ steps }) => (
  <ol className="px-5 py-3 space-y-2 text-sm text-ink-2">
    {steps.map((step, i) => (
      <li key={step} className="flex gap-3">
        <span
          aria-hidden="true"
          className="shrink-0 w-5 h-5 rounded-full bg-logo-primary/15 text-logo-primary text-xs font-semibold flex items-center justify-center"
        >
          {i + 1}
        </span>
        <span>{step}</span>
      </li>
    ))}
  </ol>
);

/** A value to enter on another device, with a button that copies it. */
const CopyRow: React.FC<{ label: string; value: string; copy: string }> = ({
  label,
  value,
  copy,
}) => (
  <div className="flex items-center gap-2">
    <span className="w-28 shrink-0 text-xs text-ink-3">{label}</span>
    <code className="flex-1 text-xs break-all select-all">{value}</code>
    <Button
      size="sm"
      variant="secondary"
      aria-label={`${copy}: ${label}`}
      onClick={() => navigator.clipboard.writeText(value)}
    >
      {copy}
    </Button>
  </div>
);

export const ServerSettings: React.FC = () => {
  const { t } = useTranslation();
  const { getSetting, refreshSettings } = useSettings();

  const [status, setStatus] = useState<ServerStatus | null>(null);
  const [bindAddress, setBindAddress] = useState(
    getSetting("server_bind_address") ?? "0.0.0.0",
  );
  const [port, setPort] = useState(String(getSetting("server_port") ?? 8350));
  const [upstreamUrl, setUpstreamUrl] = useState(
    getSetting("server_upstream")?.url ?? "",
  );
  const [upstreamKey, setUpstreamKey] = useState(
    getSetting("server_upstream")?.key ?? "",
  );
  const [hubUrl, setHubUrl] = useState(getSetting("server_hub")?.url ?? "");
  const [hubKey, setHubKey] = useState(getSetting("server_hub")?.key ?? "");
  const [deviceName, setDeviceName] = useState("");
  const [newKey, setNewKey] = useState<NewServerApiKey | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState<string | null>(null);

  const keys = getSetting("server_api_keys") ?? [];
  const enabled = getSetting("server_enabled") ?? false;
  const allowTyping = getSetting("server_allow_typing") ?? false;

  const changeTyping = async (allow: boolean) => {
    setError(null);
    const result = await commands.changeServerAllowTyping(allow);
    if (result.status === "error") setError(result.error);
    await refreshSettings();
  };

  const changeSharing = async (share: boolean) => {
    setError(null);
    const result = await commands.changeServerShareModels(share);
    if (result.status === "error") setError(result.error);
    await refreshSettings();
  };

  const loadStatus = useCallback(async () => {
    setStatus(await commands.getServerStatus());
  }, []);

  useEffect(() => {
    loadStatus();
    const off = listen<ServerStatus>("server-status-changed", (event) =>
      setStatus(event.payload),
    );
    return () => {
      off.then((unlisten) => unlisten());
    };
  }, [loadStatus]);

  const applyServer = async (nextEnabled: boolean) => {
    setError(null);
    const portNumber = Number(port);
    if (!Number.isInteger(portNumber) || portNumber < 1 || portNumber > 65535) {
      setError(t("settings.server.errors.port"));
      return;
    }
    const result = await commands.changeServerSettings(
      nextEnabled,
      bindAddress,
      portNumber,
    );
    if (result.status === "ok") {
      setStatus(result.data);
    } else {
      setError(result.error);
    }
    await refreshSettings();
  };

  const saveUpstream = async () => {
    setError(null);
    const result = await commands.changeServerUpstream(
      upstreamUrl,
      upstreamKey,
    );
    if (result.status === "ok") {
      setSaved("upstream");
      await refreshSettings();
    } else {
      setError(result.error);
    }
  };

  const saveHub = async () => {
    setError(null);
    const result = await commands.changeServerHub(hubUrl, hubKey);
    if (result.status === "ok") {
      setSaved("hub");
      await refreshSettings();
      setTimeout(loadStatus, 3000);
    } else {
      setError(result.error);
    }
  };

  const addDevice = async () => {
    setError(null);
    const result = await commands.addServerApiKey(deviceName);
    if (result.status === "ok") {
      setNewKey(result.data);
      setDeviceName("");
      await refreshSettings();
    } else {
      setError(result.error);
    }
  };

  const removeDevice = async (id: string) => {
    setError(null);
    const result = await commands.removeServerApiKey(id);
    if (result.status === "error") setError(result.error);
    if (newKey?.id === id) setNewKey(null);
    await refreshSettings();
  };

  const lastUsed = (id: string) =>
    status?.last_used.find((entry) => entry.id === id)?.at;

  const statusText = () => {
    if (!status) return "";
    if (status.running && status.listening_on) {
      return t("settings.server.status.running", {
        address: status.address ?? status.listening_on,
      });
    }
    if (status.error) {
      return t("settings.server.status.failed", { error: status.error });
    }
    return t("settings.server.status.stopped");
  };

  return (
    <div className="max-w-3xl w-full mx-auto space-y-6">
      {error && (
        <p className="px-4 text-sm text-red-500" role="alert">
          {error}
        </p>
      )}

      <SettingsGroup
        title={t("settings.server.groups.server")}
        description={t("settings.server.groups.serverDescription")}
      >
        <SettingContainer
          title={t("settings.server.enabled.title")}
          description={t("settings.server.enabled.description")}
          grouped
        >
          <Switch checked={enabled} onChange={(next) => applyServer(next)} />
        </SettingContainer>
        <SettingContainer
          title={t("settings.server.typing.title")}
          description={t("settings.server.typing.description")}
          grouped
        >
          <Switch
            checked={allowTyping}
            onChange={(next) => changeTyping(next)}
          />
        </SettingContainer>
        <SettingContainer
          title={t("settings.server.share.title")}
          description={t("settings.server.share.description")}
          grouped
        >
          <Switch
            checked={getSetting("server_share_models") ?? true}
            onChange={(next) => changeSharing(next)}
          />
        </SettingContainer>
        <SettingContainer
          title={t("settings.server.address.title")}
          description={t("settings.server.address.description")}
          grouped
        >
          <div className="flex items-center gap-2">
            <Input
              variant="compact"
              className="w-36"
              value={bindAddress}
              onChange={(e) => setBindAddress(e.target.value)}
              aria-label={t("settings.server.address.title")}
            />
            <span className="text-sm text-ink-3">:</span>
            <Input
              variant="compact"
              className="w-20"
              inputMode="numeric"
              value={port}
              onChange={(e) => setPort(e.target.value)}
              aria-label={t("settings.server.port")}
            />
            <Button
              size="sm"
              variant="secondary"
              onClick={() => applyServer(enabled)}
            >
              {t("settings.server.apply")}
            </Button>
          </div>
        </SettingContainer>
        <div className="px-5 py-3 text-sm text-ink-3 space-y-1">
          <p>{statusText()}</p>
          {status && (
            <p>
              {t("settings.server.status.counts", {
                served: status.requests_served,
                forwarded: status.requests_forwarded,
                failed: status.requests_failed,
              })}
            </p>
          )}
        </div>
      </SettingsGroup>

      <SettingsGroup
        title={t("settings.server.groups.devices")}
        description={t("settings.server.groups.devicesDescription")}
      >
        <Steps
          steps={[
            t("settings.server.devices.steps.name"),
            t("settings.server.devices.steps.key"),
            t("settings.server.devices.steps.enter"),
          ]}
        />
        {!enabled && (
          <p className="px-5 py-3 text-sm text-warning">
            {t("settings.server.devices.serverOff")}
          </p>
        )}
        {keys.length === 0 && (
          <p className="px-5 py-3 text-sm text-ink-3">
            {t("settings.server.devices.none")}
          </p>
        )}
        {keys.map((key) => {
          const used = lastUsed(key.id);
          return (
            <div
              key={key.id}
              className="px-5 py-3 flex items-center justify-between gap-4"
            >
              <div className="min-w-0">
                <p className="text-sm font-medium truncate">{key.name}</p>
                <p className="text-xs text-ink-3">
                  {t("settings.server.devices.added", {
                    time: formatTime(key.created_at),
                  })}
                  {" · "}
                  {used
                    ? t("settings.server.devices.lastUsed", {
                        time: formatTime(used),
                      })
                    : t("settings.server.devices.notUsed")}
                </p>
              </div>
              <Button
                size="sm"
                variant="danger-ghost"
                onClick={() => removeDevice(key.id)}
              >
                {t("settings.server.devices.remove")}
              </Button>
            </div>
          );
        })}
        <div className="px-5 py-3 flex items-center gap-2">
          <label htmlFor="new-device-name" className="shrink-0 text-sm">
            {t("settings.server.devices.nameLabel")}
          </label>
          <Input
            id="new-device-name"
            variant="compact"
            className="flex-1 min-w-0"
            placeholder={t("settings.server.devices.namePlaceholder")}
            value={deviceName}
            onChange={(e) => setDeviceName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && deviceName.trim()) addDevice();
            }}
          />
          <Button
            size="sm"
            variant="secondary"
            disabled={!deviceName.trim()}
            onClick={addDevice}
          >
            {t("settings.server.devices.add")}
          </Button>
        </div>
        {newKey && (
          <div className="px-5 py-3 space-y-2 bg-logo-primary/10">
            <p className="text-sm">
              {t("settings.server.devices.newKey", { name: newKey.name })}
            </p>
            {status?.address && (
              <CopyRow
                label={t("settings.server.devices.address")}
                value={status.address}
                copy={t("settings.server.devices.copy")}
              />
            )}
            <CopyRow
              label={t("settings.server.devices.key")}
              value={newKey.key}
              copy={t("settings.server.devices.copy")}
            />
            <p className="text-xs text-ink-3">
              {t("settings.server.devices.whereToEnter")}{" "}
              {t("settings.server.devices.otherNetwork")}
            </p>
          </div>
        )}
      </SettingsGroup>

      <SettingsGroup
        title={t("settings.server.groups.hub")}
        description={t("settings.server.groups.hubDescription")}
      >
        <Steps
          steps={[
            t("settings.server.hub.steps.add"),
            t("settings.server.hub.steps.enter"),
            t("settings.server.hub.steps.use"),
          ]}
        />
        <SettingContainer
          title={t("settings.server.upstream.url")}
          description={t("settings.server.hub.urlDescription")}
          grouped
          layout="stacked"
        >
          <Input
            variant="compact"
            className="w-full"
            placeholder="http://192.168.1.10:8350"
            value={hubUrl}
            onChange={(e) => {
              setHubUrl(e.target.value);
              setSaved(null);
            }}
          />
        </SettingContainer>
        <SettingContainer
          title={t("settings.server.upstream.key")}
          description={t("settings.server.hub.keyDescription")}
          grouped
          layout="stacked"
        >
          <div className="flex items-center gap-2">
            <Input
              variant="compact"
              className="min-w-0 flex-1"
              type="password"
              value={hubKey}
              onChange={(e) => {
                setHubKey(e.target.value);
                setSaved(null);
              }}
            />
            <Button size="sm" variant="secondary" onClick={saveHub}>
              {saved === "hub"
                ? t("settings.server.saved")
                : t("settings.server.save")}
            </Button>
          </div>
        </SettingContainer>
        {status && (status.hub_link || status.hub_devices.length > 0) && (
          <div className="px-5 py-3 text-sm text-ink-3 space-y-1">
            {status?.hub_link && (
              <p>
                {status.hub_link === "connected"
                  ? t("settings.server.hub.connected")
                  : status.hub_link}
              </p>
            )}
            {status && status.hub_devices.length > 0 && (
              <p>
                {t("settings.server.hub.devices", {
                  names: status.hub_devices.join(", "),
                })}
              </p>
            )}
          </div>
        )}
      </SettingsGroup>

      <SettingsGroup
        title={t("settings.server.groups.upstream")}
        description={t("settings.server.groups.upstreamDescription")}
      >
        <SettingContainer
          title={t("settings.server.upstream.url")}
          description={t("settings.server.upstream.urlDescription")}
          grouped
          layout="stacked"
        >
          <Input
            variant="compact"
            className="w-full"
            placeholder="http://192.168.1.50:8350"
            value={upstreamUrl}
            onChange={(e) => {
              setUpstreamUrl(e.target.value);
              setSaved(null);
            }}
          />
        </SettingContainer>
        <SettingContainer
          title={t("settings.server.upstream.key")}
          description={t("settings.server.upstream.keyDescription")}
          grouped
          layout="stacked"
        >
          <div className="flex items-center gap-2">
            <Input
              variant="compact"
              className="min-w-0 flex-1"
              type="password"
              value={upstreamKey}
              onChange={(e) => {
                setUpstreamKey(e.target.value);
                setSaved(null);
              }}
            />
            <Button size="sm" variant="secondary" onClick={saveUpstream}>
              {saved === "upstream"
                ? t("settings.server.saved")
                : t("settings.server.save")}
            </Button>
          </div>
        </SettingContainer>
      </SettingsGroup>
    </div>
  );
};
