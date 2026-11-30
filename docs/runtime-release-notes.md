Threads in a project can now write to each other across devices and accounts.

**New**

- **Project messaging.** A thread whose workspace is attached to a project can leave inbox mail (a status, a result or a question) for a thread on another member's device in the same project: `pockymoe project threads` lists the threads you can reach, and `pockymoe thread send project:DEVICE/THREAD` sends. It is mail only: it never starts, steers or queues work in the other thread, never wakes its agent by itself, and the other agent reads it when it checks its inbox. A protected device verifies the sender's membership itself.
- **Channels between projects.** By default projects cannot write to each other. An organization admin can open a channel between two projects, both ways or one way (a one-way channel carries no replies), and revoke it.
- **Project mail in the thread.** The device owner sees mail from other projects in the thread header ("Project mail"), with the sender, device, project and whether the sender was verified, as plain text.

Update a device from Settings → Check/Update.
