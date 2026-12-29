import { useEffect, useRef, useState } from 'react';
import type { ModelOptionDto } from '@pockymoe/shared';
import { modelFactsFromCatalog, type ModelFacts } from '@pockymoe/thread-ui';
import { deviceRequest } from '../lib/api';
import type { ModelPricingCatalog } from '../lib/modelPricingApi';
import { normalizeModelName } from '../desktop/devices/usage';

/**
 * A device's pricing catalog, read again when prices or models change in
 * Settings (`onRefresh`: what else is stale then). Owner only, like its endpoint.
 */
export function useModelPricing(deviceId: string | null | undefined, enabled: boolean, onRefresh?: () => void) {
  const [pricing, setPricing] = useState<{ deviceId: string | null | undefined; catalog: ModelPricingCatalog | null }>();
  const refreshed = useRef(onRefresh);
  refreshed.current = onRefresh;
  useEffect(() => {
    if (!enabled) return;
    let generation = 0;
    const refresh = () => {
      const request = ++generation;
      refreshed.current?.();
      void deviceRequest<ModelPricingCatalog>(deviceId, 'api/config/model-pricing', { cache: 'no-store' })
        .then((catalog) => { if (request === generation) setPricing({ deviceId, catalog }); })
        .catch(() => {});
    };
    refresh();
    window.addEventListener('model-pricing-updated', refresh);
    window.addEventListener('model-catalog-updated', refresh);
    return () => {
      generation++;
      window.removeEventListener('model-pricing-updated', refresh);
      window.removeEventListener('model-catalog-updated', refresh);
    };
  }, [enabled, deviceId]);
  return pricing && pricing.deviceId === deviceId ? pricing.catalog : null;
}

/** The context window and prices a model picker writes beside a model. */
export function modelFactsOf(catalog: ModelPricingCatalog | null, model: ModelOptionDto & { contextWindow?: number }): ModelFacts | null {
  const wireModel = normalizeModelName(model.model).replace(/^pm(?:route|thread)-[\da-f-]{36}-/, '');
  const rates = catalog ? modelFactsFromCatalog(catalog, { ...model, model: wireModel }) : null;
  return model.contextWindow ? { ...rates, contextWindow: model.contextWindow } : rates;
}
