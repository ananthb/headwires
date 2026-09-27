# Upstream patches, pending

Changes this project needs in upstream OpenWrt packages, kept here until they
merge. They are not applied by `feed/sdk-build.sh` and are not part of any
image; a bench that needs one builds it in the SDK by hand, by copying the
patch into that package's `patches/` directory.

| package | patch | needed for | upstream |
|---|---|---|---|
| netifd | `netifd/0001-bridge-pass-the-configured-priority-to-the-STP-daemo.patch` | §5.1 bridge priorities | not yet submitted |
| ustp | `ustp/0001-ubus-accept-the-bridge-priority-from-netifd.patch` | §5.1 bridge priorities | not yet submitted |

Delete a row, and its patch, once the fix is in the release the images build
against.
