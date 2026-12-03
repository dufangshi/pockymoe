Summary: Organization-level devices with configurable visibility and redesigned Organization UI
New: **Org-level devices.** Device owners who belong to an organization can now
  attach regular devices directly to the organization with a signed access
  ceiling (including optional terminal access). Organization admins configure
  visibility (all members, specific projects, or specific members), default
  permissions, and per-member overrides within the owner's ceiling, enforced
  both on the relay and locally on bound devices. Terminal access remains
  strictly disabled on personal shares and project attachments and is unlocked
  for org members only when both the owner ceiling and admin policy explicitly
  permit it.
Changed: **Organization management UI.** Rewrote the Organizations index,
  organization detail pages, and project pages with a centered layout, summary
  KPI strip, unified **Devices & Sandboxes** default tab, modal member
  invitations with search/filters, project cards, filterable activity timeline,
  and a dedicated **Settings** tab housing profile, security policy, Dokploy
  provisioner status, and Danger Zone actions. Accessible org devices now also
  appear in the Devices page and Device Switcher.
