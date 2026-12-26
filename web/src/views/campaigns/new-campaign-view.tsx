// /campaigns/new: the prepared campaign's fields, created in one POST.
import { useEffect, useState, type FormEvent } from "react";

import { ErrorAlert, ViewTitle } from "@/components/shared";
import { Button, buttonVariants } from "@/components/ui/button";
import { createCampaign, loadMachines, loadProgramOptions } from "@/lib/campaigns-api";
import {
  DEFAULT_PERMISSION_TIMEOUT,
  parseCampaignForm,
  type CampaignFormDraft,
  type ProgramOption,
} from "@/lib/campaigns";
import { enc } from "@/lib/api";
import { Link, navigate } from "@/lib/router";
import { cn } from "@/lib/utils";
import { CampaignFields } from "./campaign-form";
import { campaignsStore } from "./data";

const EMPTY_DRAFT: CampaignFormDraft = {
  programs: [],
  instruction: "",
  targets: "",
  coordinator: "",
  permissionTimeout: String(DEFAULT_PERMISSION_TIMEOUT),
};

export function NewCampaignView() {
  const [draft, setDraft] = useState<CampaignFormDraft>(EMPTY_DRAFT);
  const [programs, setPrograms] = useState<ProgramOption[] | null>(null);
  const [machines, setMachines] = useState<string[] | null>(null);
  const [loadError, setLoadError] = useState("");
  const [reload, setReload] = useState(0);
  const [errors, setErrors] = useState<{ permissionTimeout?: string }>({});
  const [busy, setBusy] = useState(false);
  const [saveError, setSaveError] = useState("");

  useEffect(() => {
    const ctrl = new AbortController();
    setLoadError("");
    Promise.all([loadProgramOptions(ctrl.signal), loadMachines(ctrl.signal)]).then(
      ([programList, machineList]) => {
        if (ctrl.signal.aborted) return;
        setPrograms(programList);
        setMachines(machineList.map((machine) => machine.name));
      },
      (e) => {
        if (!ctrl.signal.aborted) setLoadError(e instanceof Error ? e.message : String(e));
      },
    );
    return () => ctrl.abort();
  }, [reload]);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setSaveError("");
    const parsed = parseCampaignForm(draft);
    setErrors(parsed.errors);
    if (!parsed.value) return;
    setBusy(true);
    try {
      const result = await createCampaign(parsed.value);
      if (result.kind === "ok") {
        void campaignsStore.refresh();
        navigate("/campaigns/" + enc(result.id));
        return;
      }
      setSaveError(result.message);
      setReload((n) => n + 1);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="space-y-5">
      <div className="flex flex-wrap items-center gap-3">
        <Link to="/campaigns" className={cn(buttonVariants({ variant: "ghost", size: "sm" }), "-ml-2 text-muted-foreground hover:text-foreground pointer-coarse:min-h-11")}>
          ← Campaigns
        </Link>
      </div>
      <ViewTitle>New campaign</ViewTitle>
      {loadError && programs === null ? (
        <ErrorAlert title="Couldn't load programs or machines." onRetry={() => setReload((n) => n + 1)} />
      ) : (
        <form noValidate onSubmit={submit} className="max-w-3xl space-y-4 rounded-lg border bg-card p-5">
          <CampaignFields
            draft={draft}
            onChange={(next) => {
              setDraft(next);
              setSaveError("");
            }}
            errors={errors}
            canChangeFields={!busy}
            canChangeAssignment={!busy}
            programs={programs}
            machines={machines}
          />
          <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
            <Button type="submit" disabled={busy} className="max-sm:w-full pointer-coarse:min-h-11">
              {busy ? "Creating…" : "Create campaign"}
            </Button>
            {saveError && (
              <p role="alert" className="text-sm text-destructive">
                {saveError}
              </p>
            )}
          </div>
        </form>
      )}
    </div>
  );
}
