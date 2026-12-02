Agents can look up Plane work items.

**New**

- **Plane queries.** The Plane plugin keeps a local index of the work items in the projects it reads. `pockymoe plane query` finds items by project, state, assignee (`me`), labels, module, parent, priority, text or update time, and `pockymoe plane show CLOUD-46` prints one item with its latest comments. The Plane key stays on the device. Agents can use them after you turn on **Let agents on this device query Plane** in Settings > Plugins > Plane; shared threads, isolated environments and other devices cannot.

**Known limits**

- Queries need the Plane API source. A deleted work item can stay in the results until the next reconciliation (every 30 minutes by default).

Update a device from Settings → Check/Update.
