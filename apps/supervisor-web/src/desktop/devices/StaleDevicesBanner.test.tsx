import { fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, expect, it } from 'vitest';
import { setLocale } from '@pockymoe/thread-ui/i18n';
import { StaleDevicesBanner } from './StaleDevicesBanner';

afterEach(() => setLocale('en', false));

it('renders one compact line with device count, expands on disclosure click, and links each device to settings update', () => {
  setLocale('en', false);
  render(
    <MemoryRouter>
      <StaleDevicesBanner
        updatedCount={2}
        activeSpec={{ range: '24h' }}
        entries={[
          { deviceId: 'dev-1', name: 'LuisMini1', missingBreakdown: true, fallbackFrom: '24h', fallbackTo: 'today' },
          { deviceId: 'dev-2', name: 'milly-ubuntu', missingBreakdown: true },
        ]}
      />
    </MemoryRouter>,
  );

  const banner = screen.getByTestId('fleet-old-devices-notice');
  expect(banner).toHaveTextContent('2 older devices have incomplete statistics');
  expect(banner).toHaveTextContent('Showing 2 updated devices');
  // Collapsed by default so long device name lists do not clutter the top of the page.
  expect(screen.queryByTestId('fleet-stale-devices-list')).toBeNull();
  expect(banner).not.toHaveTextContent('LuisMini1');

  const toggle = screen.getByRole('button', { name: 'Show devices' });
  expect(toggle).toHaveAttribute('aria-expanded', 'false');
  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute('aria-expanded', 'true');

  const list = screen.getByTestId('fleet-stale-devices-list');
  expect(list).toHaveTextContent('LuisMini1');
  expect(list).toHaveTextContent('milly-ubuntu');
  expect(list).toHaveTextContent('Omitted from breakdowns & trends');
  expect(list).toHaveTextContent('No Last 24 hours; fell back to Today');

  const links = list.querySelectorAll<HTMLAnchorElement>('a.pd-fleet-update-link');
  expect(links).toHaveLength(2);
  expect(links[0]!.getAttribute('href')).toBe('/desktop/devices/dev-1?tab=settings&section=device');
  expect(links[1]!.getAttribute('href')).toBe('/desktop/devices/dev-2?tab=settings&section=device');

  fireEvent.click(screen.getByRole('button', { name: 'Hide' }));
  expect(screen.queryByTestId('fleet-stale-devices-list')).toBeNull();
});

it('renders nothing when there are no stale or fallback devices', () => {
  const { container } = render(
    <MemoryRouter>
      <StaleDevicesBanner updatedCount={3} activeSpec={{ range: '24h' }} entries={[]} />
    </MemoryRouter>,
  );
  expect(container.firstChild).toBeNull();
});
