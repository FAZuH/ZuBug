// /campaigns/{id}: what the campaign is doing and its fields.
import { useState, type FormEvent } from "react";

import { ErrorAlert, ErrorText, LoadingRows, ViewTitle } from "@/components/shared";
import { Button } from "@/components/ui/button";
import { updateCampaign } from "@/lib/campaigns-api";
import {
  campaignFormOf,
  editedFields,
  parseCampaignChanges,
  parseCampaignForm,
  type Campaign,
  type CampaignCoreInput,
  type CampaignFormDraft,
  type CampaignFormResult,
  type CampaignFullInput,
} from "@/lib/campaigns";
import { navigate } from "@/lib/router";
import { useMachines } from "@/views/machines/data";
import { CampaignDetailInfo } from "./campaign-detail-info";
import { CampaignFields, useAssignmentOptions } from "./campaign-form";
import { campaignDetailStore, refreshCampaign, useCampaignDetail } from "./data";
import { BackLink, CampaignHeader } from "./parts";

export function editorDraft(campaign: Campaign, edits: Partial<CampaignFormDraft>): CampaignFormDraft {
  const prepared = campaign.status === "prepared";
  const ended = campaign.status === "ended";
  const server = campaignFormOf(campaign);
  return ended ? server : { ...server, ...edits, ...(!prepared && { programs: server.programs, coordinator: server.coordinator }) };
}

export function editorSaveInput(
  campaign: Campaign,
  draft: CampaignFormDraft,
): CampaignFormResult<CampaignCoreInput | CampaignFullInput> {
  return campaign.status === "prepared" ? parseCampaignForm(draft) : parseCampaignChanges(draft);
}

/** Keep typed fields on a failed save or a failed refresh. */
export function editsAfterSave(
  edits: Partial<CampaignFormDraft>,
  result: { kind: "ok" } | { kind: "failed"; message: string },
  detailError: string,
): Partial<CampaignFormDraft> {
  return result.kind === "failed" || detailError ? edits : {};
}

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
  const draft = editorDraft(campaign, edits);
  const dirty = Object.keys(editedFields(draft, server)).length > 0;

  async function save(e: FormEvent) {
    e.preventDefault();
    if (!dirty || busy) return;
    setSaved(false);
    setSaveError("");
    const parsed = editorSaveInput(campaign, draft);
    setErrors(parsed.errors);
    if (!parsed.value) return;
    setBusy(true);
    const result = await updateCampaign(campaign.id, parsed.value);
    await refreshCampaign(campaign.id);
    const detailError = campaignDetailStore(campaign.id).getSnapshot().error;
    setBusy(false);
    setEdits((current) => editsAfterSave(current, result, detailError));
    if (result.kind === "failed") return setSaveError(result.message);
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
      {saveError && <ErrorText>{saveError}</ErrorText>}
    </form>
  );
}

export function CampaignDetailView({ id }: { id: string }) {
  const detail = useCampaignDetail(id);
  const machines = useMachines();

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
  const info = <CampaignDetailInfo key="info" detail={detail.data} machines={machines.data} />;

  return (
    <div className="max-w-3xl space-y-5">
      <BackLink />
      <CampaignHeader
        campaign={campaign}
        title={<ViewTitle>Campaign {campaign.id}</ViewTitle>}
        onDiscarded={() => navigate("/campaigns")}
      />
      {detail.error && <ErrorText>{detail.error}</ErrorText>}
      {campaign.status === "prepared" ? [editor, info] : [info, editor]}
    </div>
  );
}
