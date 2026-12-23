import React, { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { Loader2, Trash2, X } from "lucide-react";
import {
  commands,
  type ServerModel,
  type ServerModelAction,
  type ServerModelList,
} from "@/bindings";
import { DownloadMark } from "@/components/shared/DownloadMark";
import {
  ModelTable,
  Note,
  useModelFilters,
  type TableSection,
} from "@/components/shared/modelTable/ModelTable";
import { ModelTableRow } from "@/components/shared/modelTable/ModelTableRow";
import { toTableModel } from "@/components/shared/modelTable/tableModel";
import { Button } from "@/components/ui/Button";
import { Radio } from "@/components/ui/Radio";
import { formatModelSize } from "@/lib/utils/format";
import { useModelStore } from "@/stores/modelStore";
import { Legend } from "./Legend";
import { useModelEntries, type Entry } from "./modelEntries";

/** The models of the server, or of computer `device` through it, asked again while the page is open: other devices change them too. */
const useServerModels = (device: string) => {
  const [list, setList] = useState<ServerModelList | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [switching, setSwitching] = useState<string | null>(null);

  const load = useCallback(async () => {
    const result = await commands.getServerModels(device);
    if (result.status === "ok") setList(result.data);
    setError(result.status === "ok" ? null : result.error);
  }, [device]);

  const downloading =
    list?.models.some((m) => m.state === "downloading") ?? false;
  useEffect(() => {
    void load();
    const timer = setInterval(() => void load(), downloading ? 1000 : 8000);
    return () => clearInterval(timer);
  }, [load, downloading]);

  const [problem, setProblem] = useState<string | null>(null);
  const act = async (action: ServerModelAction, id: string) => {
    setProblem(null);
    if (action === "select") setSwitching(id);
    const result = await commands.changeServerModel(device, action, id);
    if (result.status === "error") setProblem(result.error);
    await load();
    setSwitching(null);
  };

  return { list, error: problem ?? error, switching, act };
};

interface RowProps {
  /** What the model is on, by name. */
  where: string;
  entry: Entry;
  model: ServerModel;
  manageable: boolean;
  /** A model is loading on the server: this one, or another. */
  switching: string | null;
  act: (action: ServerModelAction, id: string) => void;
}

const SLOT =
  "grid size-[24px] cursor-pointer place-items-center rounded-[7px] text-ink-3 hover:bg-line hover:text-text focus:outline-none focus-visible:ring-1 focus-visible:ring-logo-primary";

const ServerModelRow: React.FC<RowProps> = ({
  where,
  entry,
  model,
  manageable,
  switching,
  act,
}) => {
  const { t } = useTranslation();
  const [asking, setAsking] = useState(false);
  const loading = switching === model.id;
  const active = model.state === "active";
  const onDisk = active || model.state === "ready";
  const downloading = model.state === "downloading";
  const percent = model.percent ?? 0;
  const size = formatModelSize(entry.sizeMb);

  const mark = loading ? (
    <Loader2
      className="size-[18px] animate-spin text-ink-3"
      aria-hidden="true"
    />
  ) : onDisk ? (
    <Radio checked={active} />
  ) : (
    <DownloadMark />
  );

  const line = asking ? (
    <span className="text-text">
      {t(
        active
          ? "settings.models.server.deleteAskActive"
          : "settings.models.deleteAsk",
        { name: entry.name, size, device: where },
      )}
    </span>
  ) : loading ? (
    t("settings.models.loading")
  ) : downloading && model.then_use ? (
    <span className="tabular-nums">
      {t("settings.models.downloadingThenUse", {
        percent: Math.round(percent),
        total: size,
      })}
    </span>
  ) : model.failed && !downloading ? (
    t("settings.models.server.failed", { error: model.failed })
  ) : undefined;

  const slot = (action: "cancel" | "delete") => {
    const label = t(
      action === "cancel"
        ? "settings.models.cancelDownload"
        : "settings.models.deleteModel",
      { name: entry.name },
    );
    const Icon = action === "cancel" ? X : Trash2;
    return (
      <button
        type="button"
        title={label}
        aria-label={label}
        className={SLOT}
        onClick={(e) => {
          e.stopPropagation();
          if (action === "cancel") act("cancel", model.id);
          else setAsking(true);
        }}
      >
        <Icon className="size-[14px]" aria-hidden="true" />
      </button>
    );
  };

  return (
    <ModelTableRow
      entry={entry}
      selected={active}
      mark={mark}
      download={downloading ? { state: "downloading", percent } : null}
      line={line}
      slot={
        downloading ? (
          slot("cancel")
        ) : manageable && onDisk && !loading ? (
          slot("delete")
        ) : (
          <span />
        )
      }
      tail={
        asking ? (
          <span className="col-span-2 flex items-center justify-end gap-[6px]">
            <Button
              variant="secondary"
              size="sm"
              onClick={(e) => {
                e.stopPropagation();
                setAsking(false);
              }}
            >
              {t("settings.models.cancel")}
            </Button>
            <Button
              variant="danger"
              size="sm"
              onClick={(e) => {
                e.stopPropagation();
                setAsking(false);
                act("delete", model.id);
              }}
            >
              {t("common.delete")}
            </Button>
          </span>
        ) : undefined
      }
      onDisk={onDisk}
      onActivate={() => {
        if (asking || active || switching) return;
        if (downloading && model.then_use) return;
        act(onDisk ? "select" : "download", model.id);
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape" && asking) {
          e.preventDefault();
          e.stopPropagation();
          setAsking(false);
        }
      }}
      hint={!onDisk && !downloading ? t("settings.models.download") : undefined}
    />
  );
};

/**
 * The Models page for the server, or for computer `device` through it (empty
 * for the server): the same table, and changes for every device that uses it.
 */
export const ServerModels: React.FC<{ device: string }> = ({ device }) => {
  const { t } = useTranslation();
  const where = device || t("settings.models.server.tab");
  const { facts } = useModelEntries();
  const infos = useModelStore((s) => s.models);
  const { list, error, switching, act } = useServerModels(device);
  const { filters, setFilters, searching, matches } = useModelFilters();

  // Both apps have the same catalog, so this computer's entry describes the
  // server's model; one it doesn't know was added on the server.
  const rows = useMemo(() => {
    const known = new Map(infos.map((info) => [info.id, info]));
    return (list?.models ?? []).map((model) => {
      const info = known.get(model.id);
      const entry: Entry = info
        ? toTableModel(info, t)
        : {
            id: model.id,
            name: model.name,
            description: "",
            languages: [],
            streaming: model.streaming,
            translate: model.translate,
            sizeMb: model.size_mb,
            quant: null,
            kind: "custom",
          };
      return { entry, model };
    });
  }, [infos, list, t]);

  if (!list) {
    return error ? (
      <Note>{t("settings.models.server.unreachable", { error })}</Note>
    ) : (
      <div className="flex items-center justify-center py-16">
        <div className="size-8 animate-spin rounded-full border-2 border-logo-primary border-t-transparent" />
      </div>
    );
  }

  const byId = new Map(rows.map((r) => [r.entry.id, r.model]));
  const isRemote = (e: Entry) => byId.get(e.id)?.state === "remote";
  const byFit = (a: Entry, b: Entry) => facts.rankOf(a) - facts.rankOf(b);
  const shown = rows
    .map((r) => r.entry)
    .filter((e) => !searching || matches(e));
  const remote = shown.filter(isRemote).sort(byFit);
  const curated = remote.filter((e) => e.kind === "curated");
  const untested = remote.filter((e) => e.kind !== "curated");
  const misses = (e: Entry) => facts.missing(e.model).length > 0;

  const sections: TableSection[] = [
    {
      key: "yours",
      label: device
        ? t("settings.models.server.deviceSection", { device })
        : t("settings.models.server.section"),
      rows: shown.filter((e) => !isRemote(e)),
    },
    {
      key: "fits",
      label: t("settings.models.sections.fits"),
      rows: curated.filter((e) => !misses(e)),
    },
    {
      key: "partial",
      label: t("modelTable.missingLanguage"),
      rows: curated.filter(misses),
    },
    {
      key: "untested",
      label: t("settings.models.sections.untested"),
      rows: untested,
      note: t("settings.models.untestedNote"),
    },
  ];

  return (
    <>
      <Note>
        {error
          ? t("settings.models.server.unreachable", { error })
          : t(
              !list.manageable
                ? "settings.models.server.older"
                : device
                  ? "settings.models.server.deviceNote"
                  : "settings.models.server.note",
              { device },
            )}
      </Note>
      <ModelTable
        grading={facts}
        filters={filters}
        setFilters={setFilters}
        sections={sections.filter((s) => s.rows.length)}
        renderRow={(entry) => {
          const model = byId.get(entry.id);
          return (
            model && (
              <ServerModelRow
                key={entry.id}
                where={where}
                entry={entry}
                model={model}
                manageable={list.manageable}
                switching={switching}
                act={(action, id) => void act(action, id)}
              />
            )
          );
        }}
        actionsHead={<Legend tier={facts.tier} />}
        thinEdge
      />
    </>
  );
};
