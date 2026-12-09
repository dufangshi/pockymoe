import type { Check } from './reviewApi';

export function checkCounts(checks: Check[]) {
  return { passed: checks.filter(check => check.state === 'passed').length, failed: checks.filter(check => check.state === 'failed' || check.state === 'cancelled').length, pending: checks.filter(check => check.state === 'pending').length };
}
