#
# headwire-fabric — announcements, port roles, uplink election (design §5)
#
# SKELETON. Declares metadata and dependencies so the feed indexes and an image
# profile resolves; builds and installs nothing. Phase 3.
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire-fabric
PKG_RELEASE:=1

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

PKG_BUILD_DIR:=$(BUILD_DIR)/$(PKG_NAME)

include $(INCLUDE_DIR)/package.mk

define Package/headwire-fabric
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires fabric daemon
  #
  # mstpd because the kernel bridge speaks 802.1D-1998, whose convergence
  # timers are far too slow (§5.1). Everything else this needs is local: port
  # roles, uplink election, parent selection and link authentication all run
  # with the HEAD unreachable, which is invariant 1 and the reason this package
  # depends on nothing HEAD-side.
  #
  DEPENDS:=+libubox +libubus +libuci +mstpd
endef

define Package/headwire-fabric/description
  Fabric announcement protocol over ethertype 0x8899 and the backhaul beacon
  IE, port role detection with quarantine-before-bridging, uplink selection
  from path cost, and the claim protocol.

  Also owns bridge membership for authenticated links, including the per-STA
  4-address netdevs on the backhaul AP — hostapd is deliberately not allowed to
  bridge those itself (§5.10).

  Not yet implemented. Phase 3.
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Configure
endef

define Build/Compile
endef

define Package/headwire-fabric/install
	$(INSTALL_DIR) $(1)/sbin
endef

$(eval $(call BuildPackage,headwire-fabric))
