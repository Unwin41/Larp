/* Larp'ta karşılığı olmayan parçalar: PC hoparlörü, SDL_mixer müziği ve oyun
 * kolu. Modüller "yok" der, oyun OPL müziğine ve klavye/fareye düşer. */

#include <stdio.h>

#include "doomtype.h"
#include "i_joystick.h"
#include "i_sound.h"

static boolean no_music(void)
{
    return false;
}

static void nothing(void)
{
}

static void no_volume(int volume)
{
}

static boolean no_sound(GameMission_t mission)
{
    return false;
}

const sound_module_t sound_pcsound_module = { .Init = no_sound, .Shutdown = nothing };
const music_module_t music_sdl_module = { .Init = no_music, .Shutdown = nothing, .SetMusicVolume = no_volume };
const music_module_t music_pack_module = { .Init = no_music, .Shutdown = nothing, .SetMusicVolume = no_volume };

char *music_pack_path = "";
char *timidity_cfg_path = "";

void I_InitTimidityConfig(void)
{
}

int use_analog = 0;
int joystick_index = -1;
int joystick_turn_sensitivity = 10;
int joystick_move_sensitivity = 10;
int joystick_look_sensitivity = 10;

void I_InitJoystick(void)
{
}

void I_ShutdownJoystick(void)
{
}

void I_UpdateJoystick(void)
{
}

void I_BindJoystickVariables(void)
{
}
