#
# headwire-head — co-hosted Headwires controller (design §7.3)
#

include $(TOPDIR)/rules.mk

PKG_NAME:=headwire-head
PKG_RELEASE:=1

PKG_LICENSE:=GPL-2.0-only
PKG_MAINTAINER:=Headwires

PKG_BUILD_DIR:=$(BUILD_DIR)/$(PKG_NAME)

include $(INCLUDE_DIR)/package.mk

define Package/headwire-head
  SECTION:=net
  CATEGORY:=Network
  TITLE:=Headwires co-hosted controller (HEAD)
  DEPENDS:=+headwire
endef

define Package/headwire-head/description
  Single static Rust binary running the Headwires controller (HEAD) alongside
  the on-device headwire daemon on a capable WIRE (design §7.3).

  Includes the embedded local web UI and JSON API on port 80, Noise_XX
  management gateway on port 7788, and SQLite WAL state under
  /etc/headwire/head (preserved across sysupgrade).
endef

define Build/Prepare
	mkdir -p $(PKG_BUILD_DIR)
endef

define Build/Compile
	test -x "$(HEAD_BIN)" || { \
		echo "ERROR: missing prebuilt binary HEAD_BIN=$(HEAD_BIN) (set HEAD_BIN or build via deploy/feed/build-feed.sh / feed/sdk-build.sh)" >&2; \
		exit 1; \
	}
endef

define Package/headwire-head/conffiles
/etc/headwire/head/
endef

define Package/headwire-head/install
	$(INSTALL_DIR) $(1)/usr/sbin
	$(INSTALL_BIN) $(HEAD_BIN) $(1)/usr/sbin/head

	$(INSTALL_DIR) $(1)/etc/init.d
	$(INSTALL_BIN) ./files/headwire-head.init $(1)/etc/init.d/headwire-head

	$(INSTALL_DIR) $(1)/lib/upgrade/keep.d
	$(INSTALL_DATA) ./files/headwire-head.keep $(1)/lib/upgrade/keep.d/headwire-head

	$(INSTALL_DIR) $(1)/etc/headwire/head
endef

$(eval $(call BuildPackage,headwire-head))
