import { appendFileSync } from 'node:fs';
import path from 'node:path';
import type { Reporter, TestCase } from 'vitest/node';

// Lists every test that failed and then passed on CI's one retry, as a GitHub
// warning annotation and in the job summary. A retry keeps one slow moment
// from blocking a merge; this keeps the flaky test visible until it is fixed.
export default class FlakyReporter implements Reporter {
  private readonly flaky: { file: string; name: string; retries: number }[] = [];

  onTestCaseResult(testCase: TestCase) {
    const diagnostic = testCase.diagnostic();
    if (testCase.result().state !== 'passed' || !diagnostic?.flaky) return;
    this.flaky.push({
      // Repository-relative, as annotations need (Vitest runs in apps/supervisor-web).
      file: path.relative(path.resolve(process.cwd(), '../..'), testCase.module.moduleId),
      name: testCase.fullName,
      retries: diagnostic.retryCount,
    });
  }

  onTestRunEnd() {
    if (!this.flaky.length) return;
    const escape = (text: string) => text.replace(/%/g, '%25').replace(/\r/g, '%0D').replace(/\n/g, '%0A');
    for (const test of this.flaky) {
      console.log(`::warning file=${escape(test.file)},title=Flaky test::${escape(`${test.name} failed, then passed on retry ${test.retries}. Fix it; the retry is not a place to leave it.`)}`);
    }
    const summary = process.env.GITHUB_STEP_SUMMARY;
    if (summary) {
      const rows = this.flaky.map(test => `| \`${test.file}\` | ${test.name.replace(/\|/g, '\\|')} |`);
      appendFileSync(summary, ['### Flaky Web tests (passed only on retry)', '', '| File | Test |', '| --- | --- |', ...rows, ''].join('\n') + '\n');
    }
  }
}
