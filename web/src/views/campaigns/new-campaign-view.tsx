// /campaigns/new: the prepared campaign's fields, created in one POST.
import { useState, type FormEvent } from "react";

import { ViewTitle } from "@/components/shared";
import { Button } from "@/components/ui/button";
import { enc } from "@/lib/api";
import { createCampaign } from "@/lib/campaigns-api";
import { DEFAULT_PERMISSION_TIMEOUT, parseCampaignForm, type CampaignFormDraft } from "@/lib/campaigns";
import { navigate } from "@/lib/router";
import { CampaignFields, useAssignmentOptions } from "./campaign-form";
import { campaignsStore } from "./data";
import { BackLink } from "./parts";

const EMPTY_DRAFT: CampaignFormDraft = {
  programs: [],
  instruction: "",
  targets: "",
  coordinator: "",
  permissionTimeout: String(DEFAULT_PERMISSION_TIMEOUT),
};

export function NewCampaignView() {
  const [draft, setDraft] = useState<CampaignFormDraft>(EMPTY_DRAFT);
  const [errors, setErrors] = useState<{ permissionTimeout?: string }>({});
  const [busy, setBusy] = useState(false);
  const [saveError, setSaveError] = useState("");
  const options = useAssignmentOptions(true);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (busy) return;
    setSaveError("");
    const parsed = parseCampaignForm(draft);
    setErrors(parsed.errors);
    if (!parsed.value) return;
    setBusy(true);
    const result = await createCampaign(parsed.value);
    await campaignsStore.refresh();
    setBusy(false);
    if (result.kind === "failed") return setSaveError(result.message);
    navigate("/campaigns/" + enc(result.id));
  }

  return (
    <div className="max-w-3xl space-y-5">
      <BackLink />
      <ViewTitle>New campaign</ViewTitle>
      <form noValidate onSubmit={submit} className="space-y-4 rounded-lg border bg-card p-4 sm:p-5">
        {options.error}
        <CampaignFields
          draft={draft}
          onChange={(next) => {
            setDraft(next);
            setErrors({});
            setSaveError("");
          }}
          errors={errors}
          busy={busy}
          canChangeFields
          canChangeAssignment
          options={options}
        />
        <Button type="submit" disabled={busy} className="max-sm:w-full pointer-coarse:min-h-11">
          {busy ? "Creating…" : "Create campaign"}
        </Button>
        {saveError && (
          <p role="alert" className="text-sm text-destructive">
            {saveError}
          </p>
        )}
      </form>
    </div>
  );
}
