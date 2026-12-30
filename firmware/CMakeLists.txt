cmake_minimum_required(VERSION 3.13)

include(pico_sdk_import.cmake)

project(ws2811_pico_ddp C CXX ASM)
set(CMAKE_C_STANDARD 11)
set(CMAKE_CXX_STANDARD 17)

pico_sdk_init()

add_executable(ws2811_pico_ddp
    src/main.c
    src/w5500.c
    src/dhcp.c
    src/ota.c
    src/bit_transpose.c
    src/ddp_parser.c
)

pico_generate_pio_header(ws2811_pico_ddp ${CMAKE_CURRENT_LIST_DIR}/src/ws2811.pio)

target_include_directories(ws2811_pico_ddp PRIVATE
    ${CMAKE_CURRENT_LIST_DIR}/src
)

target_link_libraries(ws2811_pico_ddp
    pico_stdlib
    pico_multicore
    hardware_pio
    hardware_dma
    hardware_spi
    hardware_flash
    hardware_sync
    hardware_watchdog
)

# Run entirely from 264 KB SRAM to eliminate XIP flash cache misses at 400 FPS
pico_set_binary_type(ws2811_pico_ddp copy_to_ram)

if(DEFINED PICO_NODE_ID)
    target_compile_definitions(ws2811_pico_ddp PRIVATE PICO_NODE_ID=${PICO_NODE_ID})
endif()

# Optional fallback static IPv4 when DHCP is unavailable (default: 192.168.1.(200+node_id), gw 192.168.1.1)
foreach(var STATIC_IP_A STATIC_IP_B STATIC_IP_C STATIC_GW_D)
    if(DEFINED ${var})
        target_compile_definitions(ws2811_pico_ddp PRIVATE ${var}=${${var}})
    endif()
endforeach()

if(DEFINED DEFAULT_NUM_CHANNELS)
    target_compile_definitions(ws2811_pico_ddp PRIVATE DEFAULT_NUM_CHANNELS=${DEFAULT_NUM_CHANNELS})
endif()

if(DEFINED DEFAULT_LEDS_PER_CH)
    target_compile_definitions(ws2811_pico_ddp PRIVATE DEFAULT_LEDS_PER_CH=${DEFAULT_LEDS_PER_CH})
endif()

if(DEFINED SELF_TEST_RGB)
    target_compile_definitions(ws2811_pico_ddp PRIVATE SELF_TEST_RGB=${SELF_TEST_RGB})
endif()

pico_enable_stdio_usb(ws2811_pico_ddp 1)
pico_enable_stdio_uart(ws2811_pico_ddp 0)

pico_add_extra_outputs(ws2811_pico_ddp)
