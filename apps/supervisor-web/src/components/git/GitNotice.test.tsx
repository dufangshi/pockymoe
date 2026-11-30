import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { GitNotice } from './GitNotice';

afterEach(() => {
  cleanup();
});

describe('GitNotice', () => {
  it('renders tone, title, body, actions, dismiss, and collapsible raw details', () => {
    setLocale('zh-CN');
    const onRetry = vi.fn();
    const onDismiss = vi.fn();
    render(
      <GitNotice
        tone="danger"
        title="推送被拒绝"
        body="远端分支已有新提交。请先拉取更新，再重新推送。"
        details="To github.com:org/repo.git\n ! [rejected] main -> main (non-fast-forward)"
        actions={[{ id: 'pull', label: '先拉取', tone: 'primary', onClick: onRetry }]}
        onDismiss={onDismiss}
      />,
    );

    const alert = screen.getByRole('alert');
    expect(alert.getAttribute('data-tone')).toBe('danger');
    expect(screen.getByText('推送被拒绝')).toBeTruthy();
    expect(screen.getByText(/远端分支已有新提交/)).toBeTruthy();

    // Raw stderr is collapsed by default
    expect(screen.queryByText(/non-fast-forward/)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: /查看详情/ }));
    expect(screen.getByText(/non-fast-forward/)).toBeTruthy();

    // G2-07: no empty .git-notice-details-bar above <pre>; CopyButton lives on the actions row
    expect(document.querySelector('.git-notice-details-bar')).toBeNull();
    const copyBtn = screen.getByRole('button', { name: '复制详情' });
    expect(copyBtn.closest('.git-notice-actions')).not.toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '先拉取' }));
    expect(onRetry).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole('button', { name: '关闭提示' }));
    expect(onDismiss).toHaveBeenCalledTimes(1);
  });

  it('uses role=status for info notices and omits details toggle when details are empty', () => {
    setLocale('en');
    render(<GitNotice tone="info" title="Detached HEAD" body="Create a branch to save commits." />);
    expect(screen.getByRole('status')).toBeTruthy();
    expect(screen.queryByRole('button', { name: /Details/i })).toBeNull();
  });

  it('G2-04: collapses verbose body text behind Details when collapseBody is set', () => {
    setLocale('en');
    render(
      <GitNotice
        tone="warning"
        title="Device is offline"
        body="Showing cached state from before disconnection."
        collapseBody
        actions={[{ id: 'retry', label: 'Retry connection', tone: 'primary', onClick: () => {} }]}
      />,
    );

    expect(screen.getByText('Device is offline')).toBeTruthy();
    expect(screen.queryByText(/Showing cached state/)).toBeNull();
    expect(screen.queryByRole('button', { name: 'Copy details' })).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    expect(screen.getByText(/Showing cached state/)).toBeTruthy();
    expect(document.querySelector('.git-notice-details-bar')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Copy details' })).toBeNull();
  });
});
