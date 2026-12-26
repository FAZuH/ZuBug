// /campaigns/{id}: what the campaign is doing and its fields.
import { useState, type FormEvent } from "react";

import { ErrorAlert, LoadingRows, ViewTitle } from "@/components/shared";
import { Button } from "@/components/ui/button";
import { updateCampaign } from "@/lib/campaigns-api";
import {
  campaignFormOf,
  editedFields,
  parseCampaignChanges,
  parseCampaignForm,
  type Campaign,
  type CampaignFormDraft,
} from "@/lib/campaigns";
import { navigate } from "@/lib/router";
import { CampaignDetailInfo } from "./campaign-detail-info";
import { CampaignFields, useAssignmentOptions } from "./campaign-form";
import { campaignDetailStore, refreshCampaign, useCampaignDetail } from "./data";
import { BackLink, CampaignHeader } from "./parts";

function CampaignEditor({ campaign }: { campaign: Campaign }) {
  const prepared = campaign.status === "prepared";
  const ended = campaign.status === "ended";
  // Only the touched fields are held: the others follow every refresh.
  const [edits, setEdits] = useState<Partial<CampaignFormDraft>>({});
  const [errors, setErrors] = useState<{ permissionTimeout?: string }>({});
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [saveError, setSaveError] = useState("");
  const options = useAssignmentOptions(prepared);

  const server = campaignFormOf(campaign);
  const draft: CampaignFormDraft = ended
    ? server
    : { ...server, ...edits, ...(!prepared && { programs: server.programs, coordinator: server.coordinator }) };
  const dirty = Object.keys(editedFields(draft, server)).length > 0;

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!dirty || busy) return;
    setSaved(false);
    setSaveError("");
    const parsed = prepared ? parseCampaignForm(draft) : parseCampaignChanges(draft);
    setErrors(parsed.errors);
    if (!parsed.value) return;
    setBusy(true);
    const result = await updateCampaign(campaign.id, parsed.value);
    await refreshCampaign(campaign.id);
    setBusy(false);
    if (result.kind === "failed") return setSaveError(result.message);
    // If the refresh failed the server's copy here is the old one: keep the text.
    if (!campaignDetailStore(campaign.id).getSnapshot().error) setEdits({});
    setSaved(true);
  }

  return (
    <form noValidate onSubmit={save} className="space-y-4 rounded-lg border bg-card p-4 sm:p-5">
      {options.error}
      <CampaignFields
        draft={draft}
        onChange={(next) => {
          setEdits(editedFields(next, server));
          setErrors({});
          setSaved(false);
          setSaveError("");
        }}
        errors={errors}
        busy={busy}
        canChangeFields={!ended}
        canChangeAssignment={prepared}
        options={options}
      />
      {!ended && (
        <Button type="submit" disabled={busy || !dirty} className="max-sm:w-full pointer-coarse:min-h-11">
          {busy ? "Saving…" : "Save"}
        </Button>
      )}
      <p role="status" className="sr-only">
        {saved ? "Saved." : ""}
      </p>
      {saveError && (
        <p role="alert" className="text-sm text-destructive">
          {saveError}
        </p>
      )}
    </form>
  );
}

export function CampaignDetailView({ id }: { id: string }) {
  const detail = useCampaignDetail(id);

  if (!detail.data) {
    return (
      <div className="max-w-3xl space-y-4">
        <BackLink />
        {detail.error ? (
          <ErrorAlert title="Couldn't load the campaign." onRetry={() => void campaignDetailStore(id).refresh()}>
            {detail.error}
          </ErrorAlert>
        ) : (
          <LoadingRows count={5} />
        )}
      </div>
    );
  }

  const campaign = detail.data.campaign;
  const editor = <CampaignEditor key="editor" campaign={campaign} />;
  const info = <CampaignDetailInfo key="info" detail={detail.data} />;

  return (
    <div className="max-w-3xl space-y-5">
      <BackLink />
      <CampaignHeader
        campaign={campaign}
        title={<ViewTitle>Campaign {campaign.id}</ViewTitle>}
        onDiscarded={() => navigate("/campaigns")}
      />
      {detail.error && (
        <p role="alert" className="text-sm text-destructive">
          {detail.error}
        </p>
      )}
      {campaign.status === "prepared" ? [editor, info] : [info, editor]}
    </div>
  );
}
