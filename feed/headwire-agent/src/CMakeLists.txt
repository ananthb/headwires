cmake_minimum_required(VERSION 3.13)

project(headwire-agent C)

add_definitions(-Os -Wall -Wextra -Werror --std=gnu99 -ffunction-sections -fdata-sections)

# Section GC, same arrangement as headwire-safety: the target is GNU ld, the
# Apple branch only lets the host compile-check link.
if(APPLE)
  set(CMAKE_EXE_LINKER_FLAGS "${CMAKE_EXE_LINKER_FLAGS} -Wl,-dead_strip")
else()
  set(CMAKE_EXE_LINKER_FLAGS "${CMAKE_EXE_LINKER_FLAGS} -Wl,--gc-sections")
endif()

# In the OpenWrt build, Build/Prepare drops Monocypher's two files beside
# this list (fetched by the package Makefile, hash-pinned); on a dev host the
# library comes from the toolchain (nix). Same code either way.
if(EXISTS ${CMAKE_CURRENT_SOURCE_DIR}/monocypher.c)
  add_library(monocypher_lib STATIC monocypher.c)
  target_include_directories(monocypher_lib PUBLIC ${CMAKE_CURRENT_SOURCE_DIR})
  set(monocypher monocypher_lib)
else()
  find_library(monocypher NAMES monocypher)
endif()

find_library(ubox NAMES ubox)
find_library(ubus NAMES ubus)
find_library(blobmsg_json NAMES blobmsg_json)

# The Noise core is a library because two daemons consume it: the agent
# (initiator, §6.1) and the fabric daemon (responder, §5.10).
add_library(hwnoise STATIC
	blake2s.c
	hwnoise.c
)
target_link_libraries(hwnoise ${monocypher})

add_executable(headwire-agent
	main.c
	identity.c
	seed.c
	session.c
	umdns.c
)
target_link_libraries(headwire-agent hwnoise ${ubox} ${ubus} ${blobmsg_json})

# Interop test binaries; not installed on devices.
add_executable(hwnoise-test-dial test_dial.c)
target_link_libraries(hwnoise-test-dial hwnoise)

add_executable(hwtest-provider test_provider.c)
target_link_libraries(hwtest-provider ${ubox} ${ubus})

install(TARGETS headwire-agent RUNTIME DESTINATION sbin)
