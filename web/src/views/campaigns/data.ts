// Stores for the campaign pages: the list and each current detail repeat every
// ten seconds while visible, keeping the last answer on screen when one fails.
import { useSyncExternalStore } from "react";

import { loadCampaignDetail, loadCampaigns } from "@/lib/campaigns-api";
import type { Campaign, CampaignDetail } from "@/lib/campaigns";
import { browserHost } from "@/lib/poller";
import { ResourceStore, type Resource } from "@/views/overview/resource-store";

export const CAMPAIGN_POLL_MS = 10_000;

export const campaignsStore = new ResourceStore<Campaign[]>(browserHost, loadCampaigns, CAMPAIGN_POLL_MS);

const detailStores = new Map<string, ResourceStore<CampaignDetail>>();

export function campaignDetailStore(id: string): ResourceStore<CampaignDetail> {
  let store = detailStores.get(id);
  if (!store) {
    store = new ResourceStore<CampaignDetail>(browserHost, (signal) => loadCampaignDetail(id, signal), CAMPAIGN_POLL_MS);
    detailStores.set(id, store);
  }
  return store;
}

/** Resolves when the list and the detail are newer than this call. */
export function refreshCampaign(id: string): Promise<unknown> {
  return Promise.all([campaignsStore.refresh(), campaignDetailStore(id).refresh()]);
}

export function useCampaigns(): Resource<Campaign[]> {
  return useSyncExternalStore(campaignsStore.subscribe, campaignsStore.getSnapshot, campaignsStore.getSnapshot);
}

export function useCampaignDetail(id: string): Resource<CampaignDetail> {
  const store = campaignDetailStore(id);
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}
