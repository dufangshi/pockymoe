import { ApiError } from './api';
import { connectionErrorMessage } from './connections';
import { useModelText, type ModelTextKey } from './upstreamI18n';

/** What one test request found: no text from the upstream, and no credential. */
export type ConnectionDiagnosis = {
  ok: boolean;
  /** Where it stopped: configuration, tls, network, authentication, … */
  stage?: string | null;
  code?: string;
  /** The HTTP status the upstream answered with. */
  status?: number | null;
  latencyMs?: number;
  checkedAt?: string;
  model?: string;
  /** The device's own English text, for a code this page does not know. */
  message?: string;
  suggestion?: string | null;
};

/** What went wrong and what to do about it, per code (`diagnosis.rs`). */
const failures: Record<string, readonly [what: ModelTextKey, advice: ModelTextKey]> = {
  invalid_configuration: ['testInvalidConfiguration', 'testInvalidConfigurationFix'],
  model_not_configured: ['testModelNotConfigured', 'testModelNotConfiguredFix'],
  tls_failed: ['testTlsFailed', 'testTlsFailedFix'],
  dns_failed: ['testDnsFailed', 'testDnsFailedFix'],
  timeout: ['testTimeout', 'testTimeoutFix'],
  connection_failed: ['testConnectionFailed', 'testConnectionFailedFix'],
  connection_interrupted: ['testConnectionInterrupted', 'testConnectionInterruptedFix'],
  credentials_rejected: ['testCredentialsRejected', 'testCredentialsRejectedFix'],
  access_denied: ['testAccessDenied', 'testAccessDeniedFix'],
  quota_exhausted: ['testQuotaExhausted', 'testQuotaExhaustedFix'],
  rate_limited: ['testRateLimited', 'testRateLimitedFix'],
  model_unavailable: ['testModelUnavailable', 'testModelUnavailableFix'],
  redirected: ['testRedirected', 'testRedirectedFix'],
  route_not_found: ['testRouteNotFound', 'testRouteNotFoundFix'],
  request_rejected: ['testRequestRejected', 'testRequestRejectedFix'],
  unexpected_response: ['testUnexpectedResponse', 'testUnexpectedResponseFix'],
  response_too_large: ['testResponseTooLarge', 'testResponseTooLargeFix'],
  incomplete_response: ['testIncompleteResponse', 'testIncompleteResponseFix'],
  empty_response: ['testEmptyResponse', 'testEmptyResponseFix'],
  upstream_error: ['testUpstreamError', 'testUpstreamErrorFix'],
};

function diagnosisOf(error: unknown): ConnectionDiagnosis | null {
  const found =
    error instanceof ApiError
      ? (error.payload.details?.diagnosis as ConnectionDiagnosis | undefined)
      : undefined;
  return found && typeof found === 'object' ? found : null;
}

/** Turns a test's outcome into one line; Supervisors without a diagnosis keep their text. */
export function useConnectionTestText() {
  const text = useModelText();
  return {
    /** Shown where a test is started: it is a real request. */
    cost: text('testCost'),
    passed(name: string, { model, latencyMs }: ConnectionDiagnosis): string | null {
      if (!model) return null;
      return typeof latencyMs === 'number'
        ? text('testPassedTime', { name, model, ms: latencyMs })
        : text('testPassed', { name, model });
    },
    failed(error: unknown, fallback: string): string {
      const found = diagnosisOf(error);
      const known = found?.code ? failures[found.code] : undefined;
      if (!found || !known) return connectionErrorMessage(error, fallback);
      const facts = [
        found.status ? `HTTP ${found.status}` : '',
        found.model ?? '',
        typeof found.latencyMs === 'number' ? `${found.latencyMs} ms` : '',
      ].filter(Boolean);
      return text(facts.length ? 'testFailedFacts' : 'testFailed', {
        what: text(known[0]),
        advice: text(known[1]),
        facts: facts.join(' · '),
      });
    },
  };
}
