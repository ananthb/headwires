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

find_library(monocypher NAMES monocypher)

# The Noise core is a library because two daemons consume it: the agent
# (initiator, §6.1) and the fabric daemon (responder, §5.10).
add_library(hwnoise STATIC
	blake2s.c
	hwnoise.c
)
target_link_libraries(hwnoise ${monocypher})

# Interop test binary; not installed on devices.
add_executable(hwnoise-test-dial test_dial.c)
target_link_libraries(hwnoise-test-dial hwnoise)

install(TARGETS hwnoise ARCHIVE DESTINATION lib)
