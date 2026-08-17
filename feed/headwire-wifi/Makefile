#
# headwire-wifi — hostapd/wpa_supplicant glue, backhaul vifs (design §5.4, §5.10)
#
# SKELETON. Declares metadata and dependencies so the feed indexes and an image
# profile resolves; builds and installs nothing. Phase 3.
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire-wifi
PKG_RELEASE:=1

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

PKG_BUILD_DIR:=$(BUILD_DIR)/$(PKG_NAME)

include $(INCLUDE_DIR)/package.mk

define Package/headwire-wifi
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires backhaul radio management
  #
  # wpad-openssl specifically, not wpad. DPP is built only into the `full`
  # variant; wpad-wolfssl omits it entirely and wpad-mbedtls has it compiled in
  # but unproven at runtime (§12). The backhaul has no other key management —
  # there is no password to fall back to.
  #
  DEPENDS:=+libubox +libubus +libuci +wpad-openssl
endef

define Package/headwire-wifi/description
  Backhaul vif management: the hidden 4-address AP and STA, DPP connector
  installation, parent selection from scan results, and the vendor IE that
  carries fabric announcements in beacons and probe responses.

  Blocked on section 12: DPP key management combined with 4-address mode on a
  hidden BSS is unverified on real hardware, and the whole backhaul security
  model rests on it. Test that before building anything here.

  Not yet implemented. Phase 3.
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Configure
endef

define Build/Compile
endef

define Package/headwire-wifi/install
	$(INSTALL_DIR) $(1)/sbin
endef

$(eval $(call BuildPackage,headwire-wifi))
